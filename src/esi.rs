use crate::store::{now, AssetItem, Price, Tokens, Wallet};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub const ESI: &str = "https://esi.evetech.net/latest";
pub const DATASOURCE: &str = "datasource=tranquility";
pub const SSO_AUTHORIZE: &str = "https://login.eveonline.com/v2/oauth/authorize";
pub const SSO_TOKEN: &str = "https://login.eveonline.com/v2/oauth/token";
pub const SCOPES: &str = "esi-assets.read_corporation_assets.v1 esi-wallet.read_corporation_wallets.v1 esi-universe.read_structures.v1";

pub struct Resp {
    pub status: u16,
    pub body: String,
    pub headers: HashMap<String, String>,
}

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(90))
        .user_agent("eve-corp-assets/0.1 (local tool)")
        .build()
}

/// SSO 专用：更短的超时，避免授权换取令牌时长时间挂起
pub fn sso_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        .user_agent("eve-corp-assets/0.1 (local tool)")
        .build()
}

fn collect(res: ureq::Response) -> Result<Resp, String> {
    let status = res.status();
    let mut headers = HashMap::new();
    for name in ["x-pages", "etag", "x-esi-error-limit-remain"] {
        if let Some(v) = res.header(name) {
            headers.insert(name.to_string(), v.to_string());
        }
    }
    let body = res.into_string().unwrap_or_default();
    Ok(Resp {
        status,
        body,
        headers,
    })
}

pub fn request(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<(&str, String)>,
) -> Result<Resp, String> {
    let mut req = agent.request(method, url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    let res = match body {
        Some((ct, b)) => req.set("Content-Type", ct).send_string(&b),
        None => req.call(),
    };
    match res {
        Ok(r) => collect(r),
        Err(ureq::Error::Status(_, r)) => collect(r),
        Err(ureq::Error::Transport(t)) => Err(t.to_string()),
    }
}

pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
    format!(
        "{SSO_AUTHORIZE}?response_type=code&redirect_uri={}&client_id={}&scope={}&state={}",
        urlencoding::encode(redirect_uri),
        urlencoding::encode(client_id),
        urlencoding::encode(SCOPES),
        urlencoding::encode(state)
    )
}

#[derive(serde::Deserialize)]
struct TokenResp {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: i64,
}

fn basic_auth(client_id: &str, secret: &str) -> String {
    use base64::engine::general_purpose::STANDARD;
    format!(
        "Basic {}",
        STANDARD.encode(format!("{client_id}:{secret}"))
    )
}

fn parse_token_resp(body: &str, old_refresh: &str) -> Result<Tokens, String> {
    let tr: TokenResp =
        serde_json::from_str(body).map_err(|e| format!("解析令牌失败: {e} :: {body}"))?;
    let (character_id, character_name) = jwt_claims(&tr.access_token).unwrap_or((0, String::new()));
    let refresh_token = if tr.refresh_token.is_empty() {
        old_refresh.to_string()
    } else {
        tr.refresh_token
    };
    Ok(Tokens {
        access_token: tr.access_token,
        refresh_token,
        expires_at: now() + tr.expires_in.max(0) - 30,
        character_id,
        character_name,
    })
}

pub fn exchange_code(
    agent: &ureq::Agent,
    client_id: &str,
    secret: &str,
    code: &str,
) -> Result<Tokens, String> {
    let form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}",
        urlencoding::encode(code),
        urlencoding::encode(&crate::redirect_uri())
    );
    let req = agent
        .post(SSO_TOKEN)
        .set("Authorization", &basic_auth(client_id, secret))
        .set("Content-Type", "application/x-www-form-urlencoded");
    let res = match req.send_string(&form) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => return Err(format!("连接 SSO 失败: {t}")),
    };
    let status = res.status();
    let body = res.into_string().unwrap_or_default();
    if status != 200 {
        return Err(format!("SSO 换取令牌失败 ({status}): {}", brief_err(&body)));
    }
    parse_token_resp(&body, "")
}

pub fn refresh_token(
    agent: &ureq::Agent,
    client_id: &str,
    secret: &str,
    refresh: &str,
) -> Result<Tokens, String> {
    let form = format!(
        "grant_type=refresh_token&refresh_token={}",
        urlencoding::encode(refresh)
    );
    let req = agent
        .post(SSO_TOKEN)
        .set("Authorization", &basic_auth(client_id, secret))
        .set("Content-Type", "application/x-www-form-urlencoded");
    let res = match req.send_string(&form) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => return Err(format!("连接 SSO 失败: {t}")),
    };
    let status = res.status();
    let body = res.into_string().unwrap_or_default();
    if status != 200 {
        return Err(format!("刷新令牌失败 ({status}): {}", brief_err(&body)));
    }
    parse_token_resp(&body, refresh)
}

/// 读取 JWT 负载（本地使用，不做签名校验），返回 (角色ID, 角色名)
pub fn jwt_claims(token: &str) -> Option<(i64, String)> {
    let payload = token.split('.').nth(1)?;
    let raw = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let sub = v.get("sub")?.as_str()?;
    let id = sub.rsplit(':').next()?.parse::<i64>().ok()?;
    let name = v
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .to_string();
    Some((id, name))
}

pub fn character_corp(agent: &ureq::Agent, char_id: i64) -> Result<(i64, String), String> {
    let r = request(
        agent,
        "GET",
        &format!("{ESI}/characters/{char_id}/?{DATASOURCE}"),
        None,
        None,
    )?;
    if r.status != 200 {
        return Err(format!("读取角色信息失败 ({})", r.status));
    }
    let v: serde_json::Value = serde_json::from_str(&r.body).map_err(|e| e.to_string())?;
    let corp_id = v
        .get("corporation_id")
        .and_then(|x| x.as_i64())
        .ok_or("角色信息缺少 corporation_id")?;
    Ok((corp_id, String::new()))
}

pub fn corp_name(agent: &ureq::Agent, corp_id: i64) -> String {
    request(
        agent,
        "GET",
        &format!("{ESI}/corporations/{corp_id}/?{DATASOURCE}"),
        None,
        None,
    )
    .ok()
    .and_then(|r| serde_json::from_str::<serde_json::Value>(&r.body).ok())
    .and_then(|v| {
        let name = v.get("name")?.as_str()?.to_string();
        let ticker = v
            .get("ticker")
            .and_then(|t| t.as_str())
            .map(|t| format!(" [{t}]"))
            .unwrap_or_default();
        Some(format!("{name}{ticker}"))
    })
    .unwrap_or_default()
}

pub fn fetch_assets(
    agent: &ureq::Agent,
    corp_id: i64,
    token: &str,
) -> Result<Vec<AssetItem>, String> {
    let mut all: Vec<AssetItem> = Vec::new();
    let mut page = 1;
    loop {
        let url = format!("{ESI}/corporations/{corp_id}/assets/?{DATASOURCE}&page={page}");
        let r = request(agent, "GET", &url, Some(token), None)?;
        if r.status == 403 {
            return Err("没有读取军团资产的权限：请使用有 Accountant / Director 角色的角色授权".into());
        }
        if r.status == 420 || r.status == 429 {
            return Err("ESI 限流，请稍后再试".into());
        }
        if r.status != 200 {
            return Err(format!("读取资产失败 ({}) 第 {page} 页: {}", r.status, snippet(&r.body)));
        }
        let items: Vec<AssetItem> =
            serde_json::from_str(&r.body).map_err(|e| format!("解析资产失败: {e}"))?;
        all.extend(items);
        let pages = r
            .headers
            .get("x-pages")
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(1);
        if page >= pages || page >= 500 {
            break;
        }
        page += 1;
        std::thread::sleep(Duration::from_millis(60));
    }
    Ok(all)
}

pub fn fetch_wallets(
    agent: &ureq::Agent,
    corp_id: i64,
    token: &str,
) -> Result<Vec<Wallet>, String> {
    let r = request(
        agent,
        "GET",
        &format!("{ESI}/corporations/{corp_id}/wallets/?{DATASOURCE}"),
        Some(token),
        None,
    )?;
    if r.status != 200 {
        return Err(format!("读取钱包失败 ({})", r.status));
    }
    serde_json::from_str(&r.body).map_err(|e| e.to_string())
}

/// 军团钱包流水（原始条目）。流水按时间从新到旧排列，遇到 `oldest` 之前的记载即停止，
/// 因此日常同步只需读第 1-2 页；首次同步会把 ESI 保留的窗口全部读回来。
#[derive(serde::Deserialize)]
pub struct RawJournal {
    pub id: i64,
    pub date: String,
    #[serde(default)]
    pub ref_type: String,
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub first_party_id: i64,
    #[serde(default)]
    pub second_party_id: i64,
    #[serde(default)]
    pub context_id: i64,
    #[serde(default)]
    pub context_id_type: String,
    #[serde(default)]
    pub reason: String,
    /// 所在钱包分部（本地补充，不来自 ESI）
    #[serde(skip)]
    pub division: i64,
}

pub fn fetch_wallet_journal(
    agent: &ureq::Agent,
    corp_id: i64,
    division: i64,
    token: &str,
    oldest: i64,
) -> Result<Vec<RawJournal>, String> {
    let mut all: Vec<RawJournal> = Vec::new();
    let mut page = 1;
    loop {
        let url = format!(
            "{ESI}/corporations/{corp_id}/wallets/{division}/journal/?{DATASOURCE}&page={page}"
        );
        let r = request(agent, "GET", &url, Some(token), None)?;
        if r.status == 403 {
            return Err("没有读取军团钱包流水的权限（需要 Accountant / Director）".into());
        }
        if r.status == 420 || r.status == 429 {
            return Err("ESI 限流，请稍后再试".into());
        }
        if r.status != 200 {
            return Err(format!("读取钱包分部 {division} 流水失败 ({})", r.status));
        }
        let mut items: Vec<RawJournal> =
            serde_json::from_str(&r.body).map_err(|e| format!("解析钱包流水失败: {e}"))?;
        for it in items.iter_mut() {
            it.division = division;
        }
        let reached = oldest > 0 && items.iter().any(|x| x.id <= oldest);
        all.extend(items);
        let pages = r
            .headers
            .get("x-pages")
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(1);
        if reached || page >= pages || page >= 80 {
            break;
        }
        page += 1;
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(all)
}

/// 解析实体名称与类型（category 为 character / corporation / station 等）
pub fn resolve_names_detail(
    agent: &ureq::Agent,
    ids: &[i64],
) -> HashMap<i64, (String, String)> {
    let mut out: HashMap<i64, (String, String)> = HashMap::new();
    let mut queue: Vec<Vec<i64>> = ids.chunks(300).map(|c| c.to_vec()).collect();
    let mut singles = 120usize;
    while let Some(chunk) = queue.pop() {
        if chunk.is_empty() {
            continue;
        }
        if chunk.len() == 1 {
            if singles == 0 {
                continue;
            }
            singles -= 1;
        }
        match names_once(agent, &chunk) {
            Ok(m) if !m.is_empty() => out.extend(m),
            _ => {
                if chunk.len() > 1 {
                    let mid = chunk.len() / 2;
                    queue.push(chunk[mid..].to_vec());
                    queue.push(chunk[..mid].to_vec());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    out
}

fn names_once(
    agent: &ureq::Agent,
    ids: &[i64],
) -> Result<HashMap<i64, (String, String)>, String> {
    let body = serde_json::to_string(ids).map_err(|e| e.to_string())?;
    let r = request(
        agent,
        "POST",
        &format!("{ESI}/universe/names/?{DATASOURCE}"),
        None,
        Some(("application/json", body)),
    )?;
    if r.status != 200 {
        return Err(format!("名称解析返回 {}", r.status));
    }
    let v: Vec<serde_json::Value> =
        serde_json::from_str(&r.body).map_err(|e| format!("解析名称失败: {e}"))?;
    let mut out = HashMap::new();
    for item in v {
        let id = item.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
        if id <= 0 {
            continue;
        }
        let name = item
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let cat = item
            .get("category")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        out.insert(id, (name, cat));
    }
    Ok(out)
}

/// 军团资产里舰船/容器的自定义名称（需要 esi-assets.read_corporation_assets.v1）
pub fn fetch_asset_names(
    agent: &ureq::Agent,
    corp_id: i64,
    token: &str,
    ids: &[i64],
) -> Result<HashMap<i64, String>, String> {
    let mut out = HashMap::new();
    let mut chunks: Vec<Vec<i64>> = ids.chunks(1000).map(|c| c.to_vec()).collect();
    // ESI 对含无效 ID 的批次整批报错，失败时二分重试，跳过无效 ID
    while let Some(chunk) = chunks.pop() {
        let body = serde_json::to_string(&chunk).map_err(|e| e.to_string())?;
        let r = request(
            agent,
            "POST",
            &format!("{ESI}/corporations/{corp_id}/assets/names/?{DATASOURCE}"),
            Some(token),
            Some(("application/json", body)),
        )?;
        if r.status != 200 {
            if chunk.len() > 1 {
                let mid = chunk.len() / 2;
                chunks.push(chunk[..mid].to_vec());
                chunks.push(chunk[mid..].to_vec());
            }
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Vec<serde_json::Value>>(&r.body) {
            for item in v {
                if let (Some(id), Some(name)) = (
                    item.get("item_id").and_then(|x| x.as_i64()),
                    item.get("name").and_then(|x| x.as_str()),
                ) {
                    out.insert(id, name.to_string());
                }
            }
        }
    }
    Ok(out)
}

/// 公共名称解析（空间站、星系、物品类型），单次最多 1000 个
pub fn resolve_public_names(
    agent: &ureq::Agent,
    ids: &[i64],
) -> Result<HashMap<i64, String>, String> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(900) {
        let body = serde_json::to_string(chunk).map_err(|e| e.to_string())?;
        let r = request(
            agent,
            "POST",
            &format!("{ESI}/universe/names/?{DATASOURCE}"),
            None,
            Some(("application/json", body)),
        )?;
        if r.status != 200 {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Vec<serde_json::Value>>(&r.body) {
            for item in v {
                if let (Some(id), Some(name)) = (
                    item.get("id").and_then(|x| x.as_i64()),
                    item.get("name").and_then(|x| x.as_str()),
                ) {
                    out.insert(id, name.to_string());
                }
            }
        }
    }
    Ok(out)
}

/// 按名称批量解析物品类型（装配助手用）。返回 小写名称 → (type_id, 官方名称)
pub fn resolve_type_ids(
    agent: &ureq::Agent,
    names: &[String],
) -> HashMap<String, (i64, String)> {
    let mut out = HashMap::new();
    for chunk in names.chunks(500) {
        let body = match serde_json::to_string(chunk) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let r = match request(
            agent,
            "POST",
            &format!("{ESI}/universe/ids/?{DATASOURCE}"),
            None,
            Some(("application/json", body)),
        ) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if r.status != 200 {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(&r.body) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(arr) = v.get("inventory_types").and_then(|x| x.as_array()) {
            for it in arr {
                if let (Some(id), Some(name)) = (
                    it.get("id").and_then(|x| x.as_i64()),
                    it.get("name").and_then(|x| x.as_str()),
                ) {
                    out.insert(name.to_ascii_lowercase(), (id, name.to_string()));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    out
}

pub fn resolve_structure(agent: &ureq::Agent, id: i64, token: &str) -> Option<String> {
    let r = request(
        agent,
        "GET",
        &format!("{ESI}/universe/structures/{id}/?{DATASOURCE}"),
        Some(token),
        None,
    )
    .ok()?;
    if r.status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&r.body).ok()?;
    v.get("name")?.as_str().map(|s| s.to_string())
}

/// Jita 最低卖单估价（Fuzzwork 聚合接口，一次可查多类型）
pub fn fetch_prices(
    agent: &ureq::Agent,
    region_id: i64,
    ids: &[i64],
) -> Result<HashMap<i64, Price>, String> {
    let mut out: HashMap<i64, Price> = HashMap::new();
    for chunk in ids.chunks(150) {
        let list = chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let url = format!(
            "https://market.fuzzwork.co.uk/aggregates/?region={region_id}&types={list}"
        );
        let r = request(agent, "GET", &url, None, None)?;
        if r.status != 200 {
            return Err(format!("估价接口返回 {} ", r.status));
        }
        let v: serde_json::Value =
            serde_json::from_str(&r.body).map_err(|e| format!("解析估价失败: {e}"))?;
        if let Some(map) = v.as_object() {
            for (k, item) in map {
                let id = match k.parse::<i64>() {
                    Ok(id) => id,
                    Err(_) => continue,
                };
                let sell_min = item
                    .get("sell")
                    .and_then(|s| s.get("min"))
                    .and_then(|x| x.as_str())
                    .and_then(|x| x.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let buy_max = item
                    .get("buy")
                    .and_then(|b| b.get("max"))
                    .and_then(|x| x.as_str())
                    .and_then(|x| x.parse::<f64>().ok())
                    .unwrap_or(0.0);
                out.insert(
                    id,
                    Price {
                        sell_min,
                        buy_max,
                    },
                );
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    Ok(out)
}

fn snippet(s: &str) -> String {
    s.chars().take(160).collect()
}

/// 批量查询 type_id / group_id 对应的数值字段
fn fetch_id_field<F>(agent: &ureq::Agent, ids: &[i64], url_of: F, field: &'static str) -> HashMap<i64, i64>
where
    F: Fn(i64) -> String + Sync,
{
    if ids.is_empty() {
        return HashMap::new();
    }
    let workers = 8usize;
    let chunk = ((ids.len() + workers - 1) / workers).max(1);
    let shared = std::sync::Mutex::new(HashMap::new());
    std::thread::scope(|s| {
        for part in ids.chunks(chunk) {
            let shared = &shared;
            let agent = agent.clone();
            let url_of = &url_of;
            s.spawn(move || {
                let mut local = Vec::new();
                for id in part {
                    if let Ok(r) = request(&agent, "GET", &url_of(*id), None, None) {
                        if r.status == 200 {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&r.body) {
                                if let Some(n) = v.get(field).and_then(|x| x.as_i64()) {
                                    local.push((*id, n));
                                }
                            }
                        }
                    }
                }
                shared.lock().unwrap().extend(local);
            });
        }
    });
    shared.into_inner().unwrap()
}

/// 判断哪些 type_id 属于舰船（category_id = 6）。
/// 返回 (舰船类型, 已成功判定的类型)，失败项留待下次重试。
pub fn resolve_ship_types(
    agent: &ureq::Agent,
    type_ids: &[i64],
) -> (HashSet<i64>, HashSet<i64>) {
    let group_of = fetch_id_field(
        agent,
        type_ids,
        |id| format!("{ESI}/universe/types/{id}/?{DATASOURCE}"),
        "group_id",
    );
    let group_ids: Vec<i64> = group_of
        .values()
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let category_of = fetch_id_field(
        agent,
        &group_ids,
        |id| format!("{ESI}/universe/groups/{id}/?{DATASOURCE}"),
        "category_id",
    );
    let mut ships = HashSet::new();
    let mut checked = HashSet::new();
    for (type_id, group_id) in &group_of {
        if let Some(cat) = category_of.get(group_id) {
            checked.insert(*type_id);
            if *cat == 6 {
                ships.insert(*type_id);
            }
        }
    }
    (ships, checked)
}

/// 判断某个 Charge 分组是否属于武器弹药（排除脚本、纳米修复膏、采矿晶体、指挥脉冲等）
fn is_ammo_group(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if [
        "capacitor booster",
        "command burst",
        "festival",
        "mining crystal",
        "structure",
        "script",
        "nanite",
        "probe",
        "breacher",
        "fuel",
        "modification",
        "orbital",
        "satellite",
    ]
    .iter()
    .any(|k| n.contains(k))
    {
        return false;
    }
    [
        "ammo",
        "charge",
        "crystal",
        "missile",
        "torpedo",
        "rocket",
        "bomb",
        "plasma",
        "condenser pack",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// 拉取武器弹药的 type_id（Charge 类中属于武器弹药的组），用于弹药列展示。
pub fn fetch_ammo_types(agent: &ureq::Agent) -> Result<Vec<i64>, String> {
    let cat = request(
        agent,
        "GET",
        &format!("{ESI}/universe/categories/8/?{DATASOURCE}"),
        None,
        None,
    )?;
    if cat.status != 200 {
        return Err(brief_err(&cat.body));
    }
    let v: serde_json::Value = serde_json::from_str(&cat.body).map_err(|e| e.to_string())?;
    let groups: Vec<i64> = v
        .get("groups")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|g| g.as_i64()).collect())
        .unwrap_or_default();
    let shared = std::sync::Mutex::new(Vec::<i64>::new());
    let workers = 8usize;
    let chunk = ((groups.len() + workers - 1) / workers).max(1);
    std::thread::scope(|s| {
        for part in groups.chunks(chunk) {
            let shared = &shared;
            let agent = agent.clone();
            s.spawn(move || {
                let mut local = Vec::new();
                for gid in part {
                    let url = format!("{ESI}/universe/groups/{gid}/?{DATASOURCE}");
                    if let Ok(r) = request(&agent, "GET", &url, None, None) {
                        if r.status == 200 {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&r.body) {
                                let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
                                if !is_ammo_group(name) {
                                    continue;
                                }
                                if let Some(ts) = v.get("types").and_then(|x| x.as_array()) {
                                    local.extend(ts.iter().filter_map(|t| t.as_i64()));
                                }
                            }
                        }
                    }
                }
                shared.lock().unwrap().extend(local);
            });
        }
    });
    let mut out = shared.into_inner().unwrap_or_default();
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// 把 SSO/ESI 的错误响应压缩成一行可读文本（避免把整页 HTML 塞进界面）
fn brief_err(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        for k in ["error_description", "error", "message"] {
            if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    return s.chars().take(200).collect();
                }
            }
        }
    }
    let lower = body.to_ascii_lowercase();
    let mut text = String::new();
    let mut i = 0usize;
    while i < body.len() {
        let rest = &lower[i..];
        let skip_to = if rest.starts_with("<script") {
            Some("</script>")
        } else if rest.starts_with("<style") {
            Some("</style>")
        } else if rest.starts_with('<') {
            Some(">")
        } else {
            None
        };
        if let Some(tag) = skip_to {
            match rest.find(tag) {
                Some(p) => {
                    i += p + tag.len();
                    continue;
                }
                None => break,
            }
        }
        let ch = body[i..].chars().next().unwrap();
        text.push(ch);
        i += ch.len_utf8();
    }
    let squeezed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = squeezed.chars().take(160).collect();
    if t.is_empty() {
        "未知错误".to_string()
    } else {
        t
    }
}
