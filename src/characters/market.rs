//! Read-only stocking data. Private orders, wallet rows and plans stay in a
//! separate DPAPI file, partitioned by character and destination.
use super::*;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

pub(super) const SCOPES:&str="esi-markets.read_character_orders.v1 esi-markets.structure_markets.v1 esi-wallet.read_character_wallet.v1 esi-skills.read_skills.v1";
const JITA: i64 = 60003760;
const CATALOG: &str = include_str!("../../data/ammo.json");
static PRICING: Mutex<()> = Mutex::new(());
static PROGRESS: AtomicUsize = AtomicUsize::new(0);
static WARNING: Mutex<String> = Mutex::new(String::new());

fn catalog() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(CATALOG).unwrap())
}

fn items(state: &State) -> Vec<Value> {
    let configs = state.lock().unwrap().doctrine.configs.clone();
    let mut need: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for c in configs {
        for line in crate::doctrine::parse_body(&c.text) {
            need.entry(line.name.to_ascii_lowercase())
                .or_default()
                .push(json!({"fit":c.name,"count":c.count,"qty":line.qty}));
        }
    }
    catalog()["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| {
            let en = item["en"].as_str()?.to_ascii_lowercase();
            let zh = item["zh"].as_str()?.to_ascii_lowercase();
            let mut uses = need.get(&en).cloned().unwrap_or_default();
            if zh != en {
                if let Some(more) = need.get(&zh) {
                    uses.extend_from_slice(more);
                }
            }
            if uses.is_empty() && item["base"] != true {
                return None;
            }
            let mut row = item.clone();
            row["uses"] = json!(uses);
            Some(row)
        })
        .collect()
}

fn read_book(file: &Path, private: bool) -> Result<Value> {
    match fs::read(file) {
        Ok(bytes) => {
            let data = if private {
                protect(&bytes, false)?
            } else {
                bytes
            };
            serde_json::from_slice(&data).map_err(|_| "铺货缓存损坏，已保留原文件".to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(_) => Err("无法读取铺货数据".into()),
    }
}

fn get(agent: &ureq::Agent, path: &str, auth: Option<&str>) -> Result<(Value, usize)> {
    let r = esi::request(agent, "GET", &format!("{}/{}", esi::ESI, path), auth, None)
        .map_err(|_| "ESI 网络连接失败".to_string())?;
    match r.status {
        200 => (),
        401 | 403 => return Err(format!("ESI {}，请检查角色授权及建筑访问权限", r.status)),
        x => return Err(format!("ESI 返回 {x}")),
    }
    let n = r
        .headers
        .get("x-pages")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((
        serde_json::from_str(&r.body).map_err(|_| "无法解析 ESI 数据")?,
        n,
    ))
}
fn orders(agent: &ureq::Agent, path: &str, auth: Option<&str>) -> Result<Vec<Value>> {
    let mut all = vec![];
    let mut ids = HashSet::new();
    let mut max = 1;
    for page in 1..=1000 {
        let (data, pages) = get(agent, &format!("{path}&page={page}"), auth)?;
        if page == 1 {
            max = pages
        }
        if max == 0 || max != pages {
            return Err("订单页数不完整或已变化，请重试".into());
        }
        for order in data.as_array().ok_or("订单格式异常")? {
            if !ids.insert(order["order_id"].as_i64().ok_or("订单编号缺失")?) {
                return Err("订单分页重复".into());
            }
            all.push(order.clone());
        }
        if page == max {
            return Ok(all);
        }
    }
    Err("订单页数异常".into())
}

fn sells(rows: &[Value], site: i64, ids: &HashSet<i64>) -> Result<BTreeMap<i64, Value>> {
    let mut out = BTreeMap::new();
    for row in rows {
        let t = row["type_id"].as_i64().ok_or("订单类型缺失")?;
        if row["location_id"].as_i64().ok_or("订单地点缺失")? != site
            || row["is_buy_order"] == true
            || !ids.contains(&t)
        {
            continue;
        }
        let price = row["price"]
            .as_f64()
            .filter(|p| *p > 0.)
            .ok_or("订单价格缺失")?;
        let qty = row["volume_remain"]
            .as_i64()
            .filter(|v| *v > 0)
            .ok_or("在售数量缺失")?;
        let rec = out
            .entry(t)
            .or_insert_with(|| json!({"price":price,"qty":0,"orders":0}));
        rec["price"] = json!(rec["price"].as_f64().unwrap().min(price));
        rec["qty"] = json!(rec["qty"].as_i64().unwrap() + qty);
        rec["orders"] = json!(rec["orders"].as_i64().unwrap() + 1);
    }
    Ok(out)
}

fn depth(agent: &ureq::Agent, id: i64) -> Result<Value> {
    let mut prices = Vec::new();
    for row in orders(
        agent,
        &format!(
            "markets/10000002/orders/?{}&order_type=sell&type_id={id}",
            esi::DATASOURCE
        ),
        None,
    )? {
        if row["location_id"] == JITA && row["is_buy_order"] != true && row["type_id"] == id {
            let p = row["price"]
                .as_f64()
                .filter(|p| *p > 0.)
                .ok_or("价格无效")?;
            let q = row["volume_remain"]
                .as_i64()
                .filter(|q| *q > 0)
                .ok_or("数量无效")?;
            prices.push((p, q));
        }
    }
    prices.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut levels: Vec<(f64, i64)> = Vec::new();
    for (p, q) in prices {
        match levels.last_mut() {
            Some(last) if last.0 == p => last.1 += q,
            _ => levels.push((p, q)),
        }
    }
    levels.truncate(50);
    Ok(json!({"at":now(),"levels":levels}))
}

fn refresh_prices(file: PathBuf, ids: Vec<i64>) -> Result<()> {
    let guard = PRICING.try_lock().map_err(|_| "正在获取吉他卖单")?;
    if PROGRESS.load(Ordering::Relaxed) != 0 {
        return Ok(());
    }
    let mut book = read_book(&file, false)?;
    let ids: Vec<_> = ids
        .into_iter()
        .filter(|k| now() - book[k.to_string()]["at"].as_i64().unwrap_or(0) >= 300)
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    PROGRESS.store(1, Ordering::Relaxed);
    WARNING.lock().unwrap().clear();
    drop(guard);
    std::thread::spawn(move || {
        let _lock = PRICING.lock().unwrap();
        let next = AtomicUsize::new(0);
        let results = Mutex::new(Vec::new());
        let agent = esi::sso_agent();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some(&id) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Ok(q) = depth(&agent, id) {
                            results.lock().unwrap().push((id, q));
                        }
                        PROGRESS.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(350));
                    }
                });
            }
        });
        let results = results.into_inner().unwrap();
        let failed = ids.len() - results.len();
        for (id, q) in results {
            book[id.to_string()] = q
        }
        let tmp = file.with_extension("new");
        if fs::write(&tmp, book.to_string())
            .and_then(|_| fs::rename(&tmp, &file))
            .is_err()
        {
            *WARNING.lock().unwrap() = "无法写入吉他报价".into();
        } else if failed > 0 {
            *WARNING.lock().unwrap() = format!("{failed} 项吉他报价刷新失败，保留上次价格");
        }
        PROGRESS.store(0, Ordering::Relaxed);
    });
    Ok(())
}

fn trades(
    agent: &ureq::Agent,
    token: &Tokens,
    site: i64,
    ids: &HashSet<i64>,
) -> Result<Vec<Value>> {
    let mut from = String::new();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for _ in 0..30 {
        let (data, _) = get(
            agent,
            &format!(
                "characters/{}/wallet/transactions/?{}{from}",
                token.character_id,
                esi::DATASOURCE
            ),
            Some(&token.access_token),
        )?;
        let rows = data.as_array().ok_or("钱包格式异常")?;
        let mut lowest = i64::MAX;
        for tx in rows {
            let tid = tx["transaction_id"].as_i64().ok_or("成交编号缺失")?;
            lowest = lowest.min(tid);
            let buy = tx["is_buy"].as_bool().ok_or("成交方向缺失")?;
            if !seen.insert(tid)
                || tx["is_personal"] == false
                || tx["location_id"] != if buy { JITA } else { site }
            {
                continue;
            }
            let t = tx["type_id"].as_i64().ok_or("物品编号缺失")?;
            if ids.contains(&t) {
                out.push(json!({"id":t,"buy":buy,"date":tx["date"],"qty":tx["quantity"],"price":tx["unit_price"]}));
            }
        }
        if rows.len() < 2560 {
            return Ok(out);
        }
        from = format!("&from_id={lowest}");
    }
    Err("交易记录超出分页上限".into())
}

fn live(
    shared: &Shared,
    cfg: &Config,
    token: Tokens,
    site: i64,
    ids: &HashSet<i64>,
) -> Result<Value> {
    let token = refresh_if_needed(shared, cfg, token)?;
    let auth = Some(token.access_token.as_str());
    let who = token.character_id;
    let ds = esi::DATASOURCE;
    let agent = esi::sso_agent();
    let mut data = json!({"at":now(),"errors":[]});
    let mut collect = |k: &str, label: &str, r: Result<Value>| match r {
        Ok(v) => data[k] = v,
        Err(e) => data["errors"]
            .as_array_mut()
            .unwrap()
            .push(json!(format!("{label} · {e}"))),
    };
    collect(
        "station",
        "建筑",
        get(&agent, &format!("universe/structures/{site}/?{ds}"), auth)
            .map(|(x, _)| json!({"name":x["name"],"type":x["type_id"]})),
    );
    collect(
        "skills",
        "技能",
        get(&agent, &format!("characters/{who}/skills/?{ds}"), auth).and_then(|(x, _)| {
            let mut lv = BTreeMap::new();
            for s in x["skills"].as_array().ok_or("技能数据缺失")? {
                let id = s["skill_id"].as_i64().ok_or("技能编号缺失")?;
                if [3443, 3444, 16596, 18580, 16622, 16598].contains(&id) {
                    lv.insert(
                        id,
                        s["active_skill_level"]
                            .as_i64()
                            .filter(|n| (0..=5).contains(n))
                            .ok_or("技能等级缺失")?,
                    );
                }
            }
            Ok(json!(lv))
        }),
    );
    collect(
        "orders",
        "个人订单",
        get(&agent, &format!("characters/{who}/orders/?{ds}"), auth).and_then(|(x, _)| {
            let rows = x.as_array().ok_or("个人订单格式异常")?;
            let mine: Vec<_> = rows
                .iter()
                .filter(|r| r["is_corporation"] != true)
                .cloned()
                .collect();
            Ok(json!({"count":rows.len(),"sell":sells(&mine,site,ids)?}))
        }),
    );
    collect(
        "trades",
        "钱包成交",
        trades(&agent, &token, site, ids).map(|r| json!(r)),
    );
    collect(
        "market",
        "建筑市场",
        orders(&agent, &format!("markets/structures/{site}/?{ds}"), auth)
            .and_then(|r| sells(&r, site, ids))
            .map(|r| json!(r)),
    );
    Ok(data)
}

fn execute(shared: &Shared, cfg: &Config, state: &State, v: Value) -> Result<Value> {
    let action = v["action"].as_str().unwrap_or("view");
    let item_list = items(state);
    let ids: HashSet<_> = item_list.iter().filter_map(|t| t["id"].as_i64()).collect();
    let mut a = shared.lock().unwrap();
    let private = a.file.with_file_name("ecas-stock.dat");
    let public = a.file.with_file_name("jita-sells.json");
    let mut book = read_book(&private, true)?;
    let pilots: Vec<_> = a
        .people
        .iter()
        .map(|(id, p)| json!({"id":id,"name":p.token.character_name}))
        .collect();
    let mut sites = BTreeMap::<i64, String>::new();
    for person in a.people.values() {
        for r in &person.rows {
            if r.place > 1_000_000_000_000 && !r.station.is_empty() {
                sites.entry(r.place).or_insert_with(|| r.station.clone());
            }
        }
    }
    let owner = v["owner"]
        .as_i64()
        .or_else(|| book["owner"].as_i64())
        .filter(|id| a.people.contains_key(id))
        .or_else(|| a.people.keys().next().copied())
        .unwrap_or_default();
    let site = v["site"]
        .as_i64()
        .or_else(|| book["site"].as_i64())
        .or_else(|| sites.keys().next().copied())
        .unwrap_or_default();
    let key = format!("{owner}-{site}");
    if action == "authorize" {
        return a.start_for(cfg, Some(owner), true);
    }
    if matches!(action, "sync" | "save" | "target")
        && (owner == 0
            || site <= 1_000_000_000_000
            || site > 9_007_199_254_740_991
            || v["owner"] != owner
            || v["site"] != site)
    {
        return Err("请选择已添加的角色和有效的建筑编号".into());
    }
    match action {
        "view" => (),
        "prices" => {
            if PROGRESS.load(Ordering::Relaxed) == 0 {
                refresh_prices(public.clone(), ids.iter().copied().collect())?;
            }
        }
        "target" | "save" => {
            book["owner"] = json!(owner);
            book["site"] = json!(site);
            if action == "save" {
                if !v["plan"].is_object() {
                    return Err("铺货计划无效".into());
                }
                if book["markets"][&key]["version"].as_i64().unwrap_or(0)
                    != v["version"].as_i64().unwrap_or(0)
                {
                    return Err("计划已在其他页面更新，请重新加载".into());
                }
                book["markets"][&key]["plan"] = v["plan"].clone();
                book["markets"][&key]["version"] =
                    json!(book["markets"][&key]["version"].as_i64().unwrap_or(0) + 1);
            }
            save(&private, &book)?;
            if action == "save" {
                return Ok(json!({"version":book["markets"][&key]["version"]}));
            }
        }
        "sync" => {
            a.writable()?;
            let token = a.people.get(&owner).ok_or("请先添加角色")?.token.clone();
            a.busy = true;
            drop(a);
            let result = live(shared, cfg, token, site, &ids);
            a = shared.lock().unwrap();
            a.busy = false;
            let data = result?;
            book = read_book(&private, true)?;
            book["markets"][&key]["live"] = data;
            save(&private, &book)?;
        }
        _ => return Err("未知操作".into()),
    }
    drop(a);
    let quotes = read_book(&public, false)?;
    Ok(
        json!({"items":item_list,"build":catalog()["build"],"quotes":quotes,
        "owner":owner,"site":site,"pilots":pilots,"sites":sites,"record":book["markets"][&key],
        "progress":PROGRESS.load(Ordering::Relaxed),"warning":WARNING.lock().unwrap().clone(),"now":now()}),
    )
}

pub(super) fn handle(mut req: Request, shared: &Shared, cfg: &Config, state: &State) {
    let result = match req.method().as_str() {
        "GET" => execute(shared, cfg, state, json!({})),
        "POST" => serde_json::from_reader(req.as_reader().take(1_048_576))
            .map_err(|_| "铺货参数无效".to_owned())
            .and_then(|v| execute(shared, cfg, state, v)),
        _ => Err("不支持的请求".into()),
    };
    match result {
        Ok(v) => crate::json(req, 200, v),
        Err(e) => crate::json(req, 400, json!({"error":e})),
    }
}
#[test]
fn filter_by_side_and_location() {
    let mut rows = vec![json!({"type_id":10,"location_id":12,"price":50,"volume_remain":8}); 4];
    rows[0]["price"] = json!(42);
    rows[1]["is_buy_order"] = json!(true);
    rows[2]["location_id"] = json!(11);
    let m = sells(&rows, 12, &HashSet::from([10])).unwrap();
    assert_eq!(m[&10]["qty"], 16);
    assert_eq!(m[&10]["orders"], 2);
    assert_eq!(m[&10]["price"], 42.0);
}
