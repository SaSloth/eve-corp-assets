//! Personal assets have their own SSO state, tokens and snapshots. Never use
//! these rows as corporation stock or persist them to the shared database.
use crate::{
    esi,
    store::{now, Config, Tokens},
    State,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tiny_http::Request;

mod market;
mod procurement;
const SCOPES: &str = "esi-assets.read_assets.v1 esi-universe.read_structures.v1";
type Result<T> = std::result::Result<T, String>;
type People = BTreeMap<i64, Person>;
pub type Shared = Arc<Mutex<Accounts>>;

#[derive(Serialize, Deserialize, Default)]
struct Person {
    token: Tokens,
    fetched: i64,
    rows: Vec<Row>,
    error: String,
}
#[derive(Serialize, Deserialize)]
struct Row {
    item: i64,
    kind: i64,
    name: String,
    label: String,
    qty: i64,
    price: Option<f64>,
    place: i64,
    station: String,
    path: String,
    flag: String,
    copy: bool,
}
pub struct Accounts {
    file: PathBuf,
    people: People,
    pending: HashMap<String, (i64, Option<i64>)>,
    fittings: HashMap<i64, Vec<procurement::Fit>>,
    busy: bool,
    revision: u64,
    warning: String,
}

// Windows protects both the refresh tokens and the personal inventory with
// the current user's DPAPI key. No key is bundled with the application.
#[cfg(windows)]
fn protect(input: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::null_mut;
    #[repr(C)]
    struct Blob {
        len: u32,
        ptr: *mut u8,
    }
    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptProtectData(
            data: *const Blob,
            desc: *const u16,
            entropy: *const Blob,
            reserved: *mut u8,
            prompt: *mut u8,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            data: *const Blob,
            desc: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut u8,
            prompt: *mut u8,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(ptr: *mut u8) -> *mut u8;
    }
    let data = Blob {
        len: input.len().try_into().map_err(|_| "角色数据过大")?,
        ptr: input.as_ptr().cast_mut(),
    };
    let mut out = Blob {
        len: 0,
        ptr: null_mut(),
    };
    // SAFETY: borrowed input lives through the synchronous OS call. DPAPI
    // allocates the result using LocalAlloc, and the copy precedes LocalFree.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &data,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                1,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                1,
                &mut out,
            )
        };
        if ok == 0 || out.ptr.is_null() {
            return Err("无法用当前 Windows 账户读写角色资料，原文件已保留".into());
        }
        let bytes = std::slice::from_raw_parts(out.ptr, out.len as usize).to_vec();
        LocalFree(out.ptr);
        Ok(bytes)
    }
}
#[cfg(not(windows))]
fn protect(input: &[u8], _: bool) -> Result<Vec<u8>> {
    Ok(input.to_vec())
}

fn save(file: &Path, people: &impl Serialize) -> Result<()> {
    let bytes = protect(
        &serde_json::to_vec(people).map_err(|_| "无法编码角色资料")?,
        true,
    )?;
    let tmp = file.with_extension("tmp");
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write = || -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, file)
    };
    write().map_err(|_| "保存角色资料失败，请检查数据目录权限和磁盘空间".into())
}
fn read(file: &Path) -> Result<People> {
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&protect(&bytes, false)?)
            .map_err(|_| "角色资料无法解析，已保留原文件".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(People::new()),
        Err(_) => Err("无法读取角色资料，已保留原文件".into()),
    }
}
pub fn open(dir: &Path) -> Shared {
    let file = dir.join("ecas-characters.dat");
    let (people, warning) = match read(&file) {
        Ok(p) => (p, String::new()),
        Err(e) => (People::new(), e),
    };
    Arc::new(Mutex::new(Accounts {
        file,
        people,
        warning,
        busy: false,
        revision: 0,
        pending: HashMap::new(),
        fittings: HashMap::new(),
    }))
}
impl Accounts {
    fn writable(&self) -> Result<()> {
        if !self.warning.is_empty() {
            return Err(self.warning.clone());
        }
        if self.busy {
            return Err("正在同步，请稍后再试".into());
        }
        Ok(())
    }
    fn persist(&mut self) -> Result<()> {
        self.revision += 1;
        save(&self.file, &self.people).inspect_err(|e| self.warning = e.clone())
    }
    fn attach(&mut self, t: Tokens) -> Result<()> {
        if t.character_id <= 0 || t.refresh_token.is_empty() {
            return Err("角色授权无效，请重新添加".into());
        }
        let id = t.character_id;
        self.people.entry(id).or_default().token = t;
        self.persist()
    }
    fn view(&self, full: bool, configured: bool) -> Value {
        let mut v = json!({"busy":self.busy,"revision":self.revision,"warning":self.warning,"configured":configured});
        if full {
            v["people"]=Value::Array(self.people.iter().map(|(id,p)|json!({
                "id":id,"name":p.token.character_name,"fetched":p.fetched,"error":p.error,"rows":p.rows
            })).collect());
        }
        v
    }
    fn start(&mut self, cfg: &Config, for_fittings: Option<i64>) -> Result<Value> {
        self.start_for(cfg, for_fittings, false)
    }
    fn start_for(
        &mut self,
        cfg: &Config,
        for_fittings: Option<i64>,
        market: bool,
    ) -> Result<Value> {
        self.writable()?;
        if !cfg.configured() {
            return Err("请先配置 EVE 应用".into());
        }
        let scopes = if let Some(id) = for_fittings {
            if !self.people.contains_key(&id) {
                return Err("请先添加该角色".into());
            }
            let extra = if market { market::SCOPES } else { "" };
            format!("{SCOPES} esi-fittings.read_fittings.v1 {extra}")
                .trim_end()
                .to_owned()
        } else {
            SCOPES.to_owned()
        };
        self.pending.retain(|_, (end, _)| *end > now());
        if self.pending.len() >= 16 {
            return Err("授权请求过多，请稍后再试".into());
        }
        let st = format!(
            "char-{}{}",
            if market { "market-" } else { "" },
            crate::random_state()
        );
        self.pending.insert(st.clone(), (now() + 600, for_fittings));
        let url = format!(
            "{}?response_type=code&redirect_uri={}&client_id={}&scope={}&state={st}",
            esi::SSO_AUTHORIZE,
            urlencoding::encode(&crate::redirect_uri()),
            urlencoding::encode(&cfg.client_id),
            urlencoding::encode(&scopes)
        );
        Ok(json!({"url":url}))
    }
}
fn callback(shared: &Shared, cfg: &Config, q: &HashMap<String, String>) -> Result<Option<i64>> {
    let target = {
        let mut a = shared.lock().unwrap();
        let (expires, owner) = a.pending.remove(&q["state"]).unwrap_or_default();
        if expires <= now() {
            return Err("个人授权已过期，请重新添加角色".into());
        }
        a.writable()?;
        owner
    };
    let code = q
        .get("code")
        .filter(|s| !s.is_empty())
        .ok_or("授权未完成，请检查应用是否勾选所需的个人资产、建筑、装配或市场读取权限")?;
    let token = esi::exchange_code(&esi::sso_agent(), &cfg.client_id, &cfg.client_secret, code)
        .map_err(|_| "未能完成个人授权，请检查应用设置和网络后重试")?;
    let id = token.character_id;
    if target.is_some_and(|owner| owner != id) {
        return Err("选择的角色与目标不一致，未更改已有角色，请重新授权".into());
    }
    {
        let mut a = shared.lock().unwrap();
        a.writable()?;
        a.attach(token)?;
    }
    if target.is_none() {
        schedule(shared, cfg, Some(id))?;
    }
    Ok(target)
}
pub fn handle(req: Request, state: &State, path: &str, q: &HashMap<String, String>) {
    let (shared, cfg) = {
        let a = state.lock().unwrap();
        (a.characters.clone(), a.cfg.clone())
    };
    if path == "/auth/callback" {
        return match callback(&shared, &cfg, q) {
            Ok(None) => crate::redirect(req, "/#characters"),
            Ok(Some(id)) if q["state"].starts_with("char-market-") => {
                crate::redirect(req, &format!("/#market-{id}"))
            }
            Ok(Some(id)) => crate::redirect(req, &format!("/#procurement-{id}")),
            Err(e) => crate::respond(
                req,
                400,
                "text/html; charset=utf-8",
                format!(
                    "<meta charset=utf-8><p>{}</p><a href='/#characters'>返回角色资产</a>",
                    crate::escape_html(&e)
                ),
            ),
        };
    }
    if path == "/api/characters/market" {
        return market::handle(req, &shared, &cfg, state);
    }
    if path == "/api/characters/procurement" {
        return procurement::handle(req, &shared, &cfg, state);
    }
    let id = q
        .get("id")
        .and_then(|x| x.parse::<i64>().ok())
        .filter(|n| *n > 0);
    let result = (|| -> Result<Value> {
        match (req.method().as_str(), path) {
            ("GET", "/api/characters") => Ok(shared
                .lock()
                .unwrap()
                .view(!q.contains_key("status"), cfg.configured())),
            ("POST", "/api/characters/start") => shared.lock().unwrap().start(&cfg, None),
            ("POST", "/api/characters/refresh") => {
                if q.contains_key("id") && id.is_none() {
                    return Err("角色编号无效".into());
                }
                schedule(&shared, &cfg, id)
            }
            ("POST", "/api/characters/remove") => {
                let mut a = shared.lock().unwrap();
                a.writable()?;
                let id = id.ok_or("请选择角色")?;
                let old = a.people.remove(&id).ok_or("角色不存在")?;
                if let Err(e) = a.persist() {
                    a.people.insert(id, old);
                    return Err(e);
                }
                a.fittings.remove(&id);
                Ok(json!({"ok":true}))
            }
            _ => Err("无效操作".into()),
        }
    })();
    match result {
        Ok(v) => crate::json(req, 200, v),
        Err(e) => crate::json(req, 400, json!({"error":e})),
    }
}

#[derive(Deserialize)]
struct Asset {
    item_id: i64,
    type_id: i64,
    quantity: i64,
    location_id: i64,
    location_flag: String,
    is_singleton: bool,
    #[serde(default)]
    is_blueprint_copy: bool,
}
fn pages(mut get: impl FnMut(usize) -> Result<esi::Resp>) -> Result<Vec<Asset>> {
    let mut rows = vec![];
    let mut ids = HashSet::new();
    let mut expected = None;
    for page in 1..=500 {
        let r = get(page)?;
        match r.status {
            200 => (),
            401 | 403 => return Err("个人资产权限不足或已到期，请重新添加该角色".into()),
            420 | 429 => return Err("ESI 限流，请稍后再试".into()),
            status => return Err(format!("读取第 {page} 页失败（HTTP {status}）")),
        }
        let count = r
            .headers
            .get("x-pages")
            .and_then(|x| x.parse::<usize>().ok())
            .ok_or("ESI 未返回总页数")?;
        let chunk: Vec<Asset> = serde_json::from_str(&r.body).map_err(|_| "角色资产数据不完整")?;
        if (count == 0 && !chunk.is_empty())
            || expected.is_some_and(|n| n != count)
            || (count > 1 && chunk.is_empty())
            || chunk.iter().any(|x| {
                x.item_id <= 0 || x.type_id <= 0 || x.quantity <= 0 || !ids.insert(x.item_id)
            })
        {
            return Err("资产分页不一致，请稍后重试".into());
        }
        expected = Some(count);
        rows.extend(chunk);
        if page >= count {
            return Ok(rows);
        }
        if count > 500 {
            break;
        }
    }
    Err("资产超过分页上限".into())
}
type Names = HashMap<i64, String>;
type Prices = HashMap<i64, f64>;
fn assemble(items: &[Asset], names: &Names, custom: &Names, prices: &Prices) -> Vec<Row> {
    let index: HashMap<_, _> = items.iter().map(|a| (a.item_id, a)).collect();
    let name = |a: &Asset| {
        names
            .get(&a.type_id)
            .cloned()
            .unwrap_or_else(|| format!("物品 #{}", a.type_id))
    };
    items
        .iter()
        .map(|a| {
            let mut place = a.location_id;
            let mut path = Vec::new();
            let mut seen = HashSet::from([a.item_id]);
            while let Some(p) = index.get(&place) {
                if !seen.insert(place) || path.len() >= 64 {
                    place = 0;
                    path.clear();
                    break;
                }
                let mut text = name(p);
                if let Some(label) = custom.get(&p.item_id) {
                    text.push_str(&format!(" · {label}"))
                }
                path.push(text);
                place = p.location_id;
            }
            path.reverse();
            let station = match place {
                0 => "位置未知".to_string(),
                2004 => "资产安全".to_string(),
                _ => names
                    .get(&place)
                    .cloned()
                    .unwrap_or_else(|| format!("地点 #{place}")),
            };
            Row {
                item: a.item_id,
                kind: a.type_id,
                name: name(a),
                label: custom.get(&a.item_id).cloned().unwrap_or_default(),
                qty: a.quantity,
                price: prices
                    .get(&a.type_id)
                    .copied()
                    .filter(|p| p.is_finite() && *p > 0. && !a.is_blueprint_copy),
                place,
                station,
                path: path.join(" › "),
                flag: a.location_flag.clone(),
                copy: a.is_blueprint_copy,
            }
        })
        .collect()
}
fn prices(agent: &ureq::Agent) -> Prices {
    #[derive(Deserialize)]
    struct Quote {
        type_id: i64,
        average_price: Option<f64>,
    }
    let url = format!("{}/markets/prices/?{}", esi::ESI, esi::DATASOURCE);
    agent
        .get(&url)
        .call()
        .ok()
        .and_then(|r| r.into_json::<Vec<Quote>>().ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|q| Some((q.type_id, q.average_price?)))
        .collect()
}
fn refresh_if_needed(shared: &Shared, cfg: &Config, mut token: Tokens) -> Result<Tokens> {
    let id = token.character_id;
    if token.expires_at <= now() + 60 {
        token = esi::refresh_token(
            &esi::sso_agent(),
            &cfg.client_id,
            &cfg.client_secret,
            &token.refresh_token,
        )
        .map_err(|_| "更新个人授权失败，请检查网络或重新添加该角色")?;
        if token.character_id != id {
            return Err("授权角色不匹配".into());
        }
        // Persist rotated refresh tokens even if a later page fails.
        shared.lock().unwrap().attach(token.clone())?;
    }
    Ok(token)
}
fn download(
    shared: &Shared,
    cfg: &Config,
    token: Tokens,
    agent: &ureq::Agent,
    quotes: &mut Option<Prices>,
    names: &mut Names,
) -> Result<Vec<Row>> {
    let id = token.character_id;
    let base = format!("{}/characters/{id}/assets", esi::ESI);
    let ds = esi::DATASOURCE;
    let token = refresh_if_needed(shared, cfg, token)?;
    let auth = &token.access_token;
    let items = pages(|page| {
        esi::request(
            agent,
            "GET",
            &format!("{base}/?{ds}&page={page}"),
            Some(auth),
            None,
        )
        .map_err(|_| format!("第 {page} 页连接失败，请检查网络"))
    })?;
    if items.is_empty() {
        return Ok(vec![]);
    }
    let mut custom = Names::new();
    let ids: HashSet<_> = items.iter().map(|x| x.item_id).collect();
    let singles: Vec<_> = items
        .iter()
        .filter(|x| x.is_singleton)
        .map(|x| x.item_id)
        .collect();
    for chunk in singles.chunks(1000) {
        let Ok(r) = esi::request(
            agent,
            "POST",
            &format!("{base}/names/?{ds}"),
            Some(auth),
            Some(("application/json", json!(chunk).to_string())),
        ) else {
            break;
        };
        if r.status != 200 {
            break;
        }
        if let Ok(v) = serde_json::from_str::<Vec<Value>>(&r.body) {
            for item in v {
                if let (Some(k), Some(s)) = (item["item_id"].as_i64(), item["name"].as_str()) {
                    if !s.is_empty() && s != "None" {
                        custom.insert(k, s.to_string());
                    }
                }
            }
        }
    }
    let roots: HashSet<_> = items
        .iter()
        .map(|a| a.location_id)
        .filter(|i| !ids.contains(i))
        .collect();
    // Resolve public and private names separately. Structure access is per character.
    let types: HashSet<_> = items
        .iter()
        .map(|a| a.type_id)
        .filter(|k| !names.contains_key(k))
        .collect();
    for group in [
        types,
        roots
            .iter()
            .copied()
            .filter(|i| (30_000_000..100_000_000).contains(i))
            .collect(),
    ] {
        if !group.is_empty() {
            if let Ok(map) =
                esi::resolve_public_names(agent, &group.into_iter().collect::<Vec<_>>())
            {
                names.extend(map)
            }
        }
    }
    let mut local = names.clone();
    let mut failures = 0;
    for k in roots.into_iter().filter(|i| *i >= 1_000_000_000_000) {
        if let Some(s) = esi::resolve_structure(agent, k, auth) {
            local.insert(k, s);
        } else {
            failures += 1;
            if failures >= 8 {
                break;
            }
        }
    }
    Ok(assemble(
        &items,
        &local,
        &custom,
        quotes.get_or_insert_with(|| prices(agent)),
    ))
}
fn schedule(shared: &Shared, cfg: &Config, id: Option<i64>) -> Result<Value> {
    let tokens = {
        let mut a = shared.lock().unwrap();
        a.writable()?;
        if !cfg.configured() {
            return Err("请先配置 EVE 应用".into());
        }
        let jobs: Vec<_> = a
            .people
            .iter()
            .filter(|(k, _)| id.is_none_or(|x| x == **k))
            .map(|(_, p)| p.token.clone())
            .collect();
        if jobs.is_empty() {
            return Err("请先添加角色".into());
        }
        a.busy = true;
        jobs
    };
    let shared = shared.clone();
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(25))
            .user_agent("eve-corp-assets/0.1 (local tool)")
            .build();
        let mut quotes = None;
        let mut names = Names::new();
        for token in tokens {
            let id = token.character_id;
            let result = download(&shared, &cfg, token, &agent, &mut quotes, &mut names);
            let mut a = shared.lock().unwrap();
            if let Some(p) = a.people.get_mut(&id) {
                match result {
                    Ok(rows) => {
                        p.fetched = now();
                        p.rows = rows;
                        p.error.clear()
                    }
                    Err(e) => p.error = e,
                }
            }
            if a.persist().is_err() {
                break;
            }
        }
        shared.lock().unwrap().busy = false;
    });
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(id: i64, kind: i64, place: i64) -> Asset {
        Asset {
            item_id: id,
            type_id: kind,
            quantity: 1,
            location_id: place,
            location_flag: "Cargo".into(),
            is_singleton: true,
            is_blueprint_copy: false,
        }
    }
    #[test]
    fn nested_cargo_and_blueprint_copy() {
        let mut stack = item(103, 3, 102);
        stack.quantity = 45;
        let mut copy = item(104, 4, 101);
        copy.is_blueprint_copy = true;
        let rows = assemble(
            &[item(101, 1, 6000), item(102, 2, 101), stack, copy],
            &Names::from([(1, "Ship".into()), (2, "Box".into()), (6000, "Jita".into())]),
            &Names::from([(101, "Home".into())]),
            &Prices::from([(3, 12.5), (4, 5000.)]),
        );
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[2].path, "Ship · Home › Box");
        assert_eq!(rows[2].station, "Jita");
        assert_eq!(rows[2].qty, 45);
        assert_eq!(rows[2].price, Some(12.5));
        assert!(rows[0].price.is_none() && rows[3].price.is_none());
    }
    #[test]
    fn cycle_and_unknown_root_are_safe() {
        let rows = assemble(
            &[item(10, 1, 11), item(11, 2, 10), item(12, 3, 888)],
            &Names::new(),
            &Names::new(),
            &Prices::new(),
        );
        assert_eq!(rows[0].place, 0);
        assert_eq!(rows[2].station, "地点 #888");
    }
    fn response(page: usize, count: usize) -> Result<esi::Resp> {
        Ok(esi::Resp{status:200,headers:HashMap::from([("x-pages".to_string(),count.to_string())]),
            body:json!([{"item_id":page,"type_id":34,"quantity":10,"is_singleton":false,"location_flag":"Hangar","location_id":6000}]).to_string()})
    }
    #[test]
    fn require_complete_pages() {
        assert_eq!(pages(|i| response(i, 3)).unwrap().len(), 3);
        assert!(pages(|_| response(1, 2)).is_err());
        assert!(pages(|i| response(i, 4 - i)).is_err());
        assert!(pages(|i| if i == 2 {
            Err("network".into())
        } else {
            response(i, 2)
        })
        .is_err());
        assert!(pages(|i| {
            let mut r = response(i, 2)?;
            r.headers.clear();
            Ok(r)
        })
        .is_err());
    }
    #[test]
    fn separate_vault_and_no_credentials_in_view() {
        let dir = std::env::temp_dir().join(crate::random_state());
        fs::create_dir(&dir).unwrap();
        let a = open(&dir);
        let mut vault = a.lock().unwrap();
        for id in [12, 13, 12] {
            vault
                .attach(Tokens {
                    character_id: id,
                    character_name: format!("Pilot {id}"),
                    access_token: "fake-access".into(),
                    refresh_token: "fake-refresh".into(),
                    expires_at: 0,
                })
                .unwrap();
        }
        let v = vault.view(true, true);
        assert_eq!(v["people"].as_array().unwrap().len(), 2);
        assert!(!v.to_string().contains("fake-"));
        assert_eq!(read(&vault.file).unwrap().len(), 2);
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&fs::read(&vault.file).unwrap()).contains("fake-"));
        fs::write(&vault.file, "bad data").unwrap();
        assert!(open(&dir).lock().unwrap().writable().is_err());
        assert_eq!(fs::read_to_string(&vault.file).unwrap(), "bad data");
        fs::remove_file(&vault.file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn scoped_one_use_authorization() {
        let cfg = Config {
            client_id: "test".into(),
            client_secret: "not-shared".into(),
            ..Config::default()
        };
        let a = open(&std::env::temp_dir().join(crate::random_state()));
        let link = a.lock().unwrap().start(&cfg, None).unwrap();
        let url = link["url"].as_str().unwrap();
        assert!(
            url.contains("esi-assets.read_assets.v1")
                && !url.contains("corporation")
                && !url.contains("not-shared")
        );
        let q = crate::parse_query(url);
        assert!(q["state"].starts_with("char-"));
        assert!(callback(&a, &cfg, &q).unwrap_err().contains("未完成"));
        assert!(callback(&a, &cfg, &q).unwrap_err().contains("过期"));
    }
}
