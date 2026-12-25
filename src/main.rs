#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod doctrine;
mod esi;
mod fitting;
mod implants;
mod characters;
mod model;
mod sde;
mod store;
mod tax;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use store::*;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

static REDIRECT: OnceLock<String> = OnceLock::new();
/// 固定端口：与 EVE 应用里注册的回调地址必须完全一致
const PORT: u16 = 18000;

fn redirect_uri() -> String {
    REDIRECT.get().cloned().unwrap_or_default()
}

struct App {
    store: Store,
    characters: characters::Shared,
    cfg: Config,
    tokens: Option<Tokens>,
    snap: Option<Snapshot>,
    prices: HashMap<i64, Price>,
    names: HashMap<i64, String>,
    ship_cache: ShipCache,
    ship_types: HashSet<i64>,
    prices_at: i64,
    refreshing: bool,
    error: Option<String>,
    oauth_state: String,
    auth_pending: bool,
    auth_error: Option<String>,
    next_fetch: i64,
    agent: ureq::Agent,
    /// 已缴纳的税费流水归档（本地累积）
    tax: TaxArchive,
    tax_people: TaxPeople,
    tax_fetching: bool,
    tax_next: i64,
    /// 建制配置与机库船体数量历史
    doctrine: doctrine::DoctrineStore,
}

type State = Arc<Mutex<App>>;

fn main() {
    let store = Store::new();
    let cfg: Config = store.load("config.json");
    let tokens: Option<Tokens> = {
        let t: Tokens = store.load("tokens.json");
        if t.refresh_token.is_empty() {
            None
        } else {
            Some(t)
        }
    };
    let snap_opt: Option<Snapshot> = {
        let s: Snapshot = store.load("snapshot.json");
        if s.fetched_at > 0 {
            Some(s)
        } else {
            None
        }
    };
    let book: PriceBook = store.load("prices.json");
    let names: HashMap<i64, String> = store.load("names.json");
    let ship_cache: ShipCache = store.load("ship_cache.json");
    let ship_types: HashSet<i64> = ship_cache.ships.iter().copied().collect();
    let tax_archive: TaxArchive = store.load("tax_journal.json");
    let tax_people: TaxPeople = store.load("tax_people.json");
    let doctrine_store: doctrine::DoctrineStore = store.load("doctrine.json");
    // 钱包流水缓存约 20 分钟，同步间隔不小于 15 分钟
    let tax_next = if tax_archive.fetched_at > 0 {
        tax_archive.fetched_at + 900
    } else {
        0
    };

    let mut next_fetch = 0;
    if let Some(s) = &snap_opt {
        next_fetch = s.fetched_at + (cfg.refresh_minutes.max(1) as i64) * 60;
    }

    let state: State = Arc::new(Mutex::new(App {
        characters: characters::open(&store.dir),
        store,
        cfg: cfg.clone(),
        tokens,
        snap: snap_opt,
        prices: book.prices,
        names,
        ship_cache,
        ship_types,
        prices_at: book.fetched_at,
        refreshing: false,
        error: None,
        oauth_state: String::new(),
        auth_pending: false,
        auth_error: None,
        next_fetch,
        agent: esi::agent(),
        tax: tax_archive,
        tax_people,
        tax_fetching: false,
        tax_next,
        doctrine: doctrine_store,
    }));

    // 固定端口：被占用时提示并退出，避免回调地址与注册地址不一致
    let server = match Server::http(("127.0.0.1", PORT)) {
        Ok(s) => s,
        Err(e) => {
            let msg = format!(
                "端口 {PORT} 已被占用，程序无法启动。\n\n\
                 回调地址固定为 http://localhost:{PORT}/auth/callback，\n\
                 请关闭占用该端口的程序（或上次未退出的本程序）后重试。\n\n\
                 错误信息：{e}"
            );
            state.lock().unwrap().store.log(&format!("启动失败: {msg}"));
            fatal_dialog(&msg);
            return;
        }
    };
    let _ = REDIRECT.set(format!("http://localhost:{PORT}/auth/callback"));
    {
        let mut a = state.lock().unwrap();
        a.cfg.port = PORT;
        a.store.save("config.json", &a.cfg);
    }

    spawn_timer(state.clone());
    if std::env::var("ECAS_NO_BROWSER").is_err() {
        open_browser(&format!("http://localhost:{PORT}/"));
    }

    for request in server.incoming_requests() {
        let st = state.clone();
        // 单个请求独立线程，避免刷新时界面卡死
        std::thread::spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(request, &st)));
        });
    }
}

fn open_browser(url: &str) {
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

/// 启动失败时用系统弹窗提示（release 无控制台）
#[cfg(windows)]
fn fatal_dialog(msg: &str) {
    use std::os::windows::ffi::OsStrExt;
    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    eprintln!("{msg}");
    // 无界面测试模式下不弹窗
    if std::env::var("ECAS_NO_BROWSER").is_ok() {
        return;
    }
    let text = wide(msg);
    let caption = wide("EVE 军团资产管理");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x10);
    }
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(
        hwnd: *mut core::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        utype: u32,
    ) -> i32;
}

#[cfg(not(windows))]
fn fatal_dialog(msg: &str) {
    eprintln!("{msg}");
}

fn handle(mut req: Request, state: &State) {
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let query = parse_query(&url);
    let method = req.method().clone();
    let local = |value: &str| matches!(value, "localhost:18000" | "127.0.0.1:18000");
    let header = |name: &'static str| req.headers().iter()
        .find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
    if !header("Host").is_some_and(local)
        || (method == Method::Post && header("Origin").is_some_and(|o| !o.strip_prefix("http://").is_some_and(local)))
    {
        return json(req, 403, serde_json::json!({"error": "仅允许本地应用访问"}));
    }

    if method == Method::Get && (path == "/" || path == "/index.html") {
        return respond(req, 200, "text/html; charset=utf-8", HTML.to_string());
    }
    if path == "/favicon.ico" {
        return respond(req, 204, "text/plain", String::new());
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/market.js") => respond(req,200,"application/javascript; charset=utf-8",include_str!("../web/market.js").to_owned()),
        ("GET", "/market.css") => respond(req,200,"text/css; charset=utf-8",include_str!("../web/market.css").to_owned()),
        ("GET", "/procurement.js") => respond(req,200,"application/javascript; charset=utf-8",include_str!("../web/procurement.js").to_owned()),
        ("GET", "/procurement.css") => respond(req,200,"text/css; charset=utf-8",include_str!("../web/procurement.css").to_owned()),
        ("GET", "/characters.js") => respond(req,200,"application/javascript; charset=utf-8",include_str!("../web/characters.js").to_owned()),
        ("GET", "/characters.css") => respond(req,200,"text/css; charset=utf-8",include_str!("../web/characters.css").to_owned()),
        (_, p) if p == "/api/characters" || p.starts_with("/api/characters/")
            || (p == "/auth/callback" && method == Method::Get && query.get("state").is_some_and(|s| s.starts_with("char-"))) =>
            characters::handle(req, state, p, &query),
        ("GET", "/api/implants") => json(req, 200, implants::quotes(state, query.get("refresh").is_some_and(|v| v=="1"))),
        ("GET", "/implants.json") => respond(req,200,"application/json; charset=utf-8",implants::CATALOG.to_owned()),
        ("GET", "/implants.js") => respond(req,200,"application/javascript; charset=utf-8",include_str!("../web/implants.js").to_owned()),
        ("GET", "/implants.css") => respond(req,200,"text/css; charset=utf-8",include_str!("../web/implants.css").to_owned()),
        ("GET", "/api/status") => {
            let a = state.lock().unwrap();
            let tokens = a.tokens.as_ref();
            let last = a.snap.as_ref().map(|s| s.fetched_at).unwrap_or(0);
            let body = serde_json::json!({
                "configured": a.cfg.configured(),
                "authed": tokens.is_some(),
                "character_name": tokens.map(|t| t.character_name.clone()).unwrap_or_default(),
                "character_id": tokens.map(|t| t.character_id).unwrap_or(0),
                "corp_id": a.snap.as_ref().map(|s| s.corp_id).unwrap_or(0),
                "corp_name": a.snap.as_ref().map(|s| s.corp_name.clone()).unwrap_or_default(),
                "refresh_minutes": a.cfg.refresh_minutes,
                "region_id": a.cfg.region_id,
                "last_fetch": last,
                "next_fetch": a.next_fetch,
                "refreshing": a.refreshing,
                "error": a.error,
                "auth_pending": a.auth_pending,
                "auth_error": a.auth_error,
                "has_snapshot": a.snap.is_some(),
                "item_count": a.snap.as_ref().map(|s| s.assets.len()).unwrap_or(0),
                "wallet_locked": a.snap.as_ref().map(|s| s.wallet_locked).unwrap_or(false),
                "client_id": a.cfg.client_id,
                "hangar_names": a.cfg.hangar_names,
                "callback_url": redirect_uri(),
                "prices_at": a.prices_at,
                "tax_next": a.tax_next,
                "tax_fetching": a.tax_fetching,
                "tax_fetched_at": a.tax.fetched_at,
                "tax_entries": a.tax.entries.len(),
                "now": now(),
            });
            json(req, 200, body)
        }
        ("GET", "/api/tree") => {
            let a = state.lock().unwrap();
            let body = match &a.snap {
                None => serde_json::json!({
                    "total": 0, "isk": 0, "asset_value": 0, "hangar_count": 0,
                    "item_count": 0, "ship_count": 0, "priced_count": 0,
                    "missing": [], "ships": [], "nodes": [], "ready": false
                }),
                Some(s) => {
                    let t = model::build(s, &a.prices, &a.names, &a.ship_types, &a.cfg.hangar_names);
                    let mut v = serde_json::to_value(t).unwrap_or(serde_json::json!({}));
                    if let Some(o) = v.as_object_mut() {
                        o.insert("ready".into(), serde_json::json!(true));
                        o.insert("fetched_at".into(), serde_json::json!(s.fetched_at));
                        o.insert("corp_name".into(), serde_json::json!(s.corp_name));
                        o.insert("character_name".into(), serde_json::json!(s.character_name));
                        o.insert("wallet_locked".into(), serde_json::json!(s.wallet_locked));
                    }
                    v
                }
            };
            json(req, 200, body)
        }
        ("POST", "/api/fitting/calc") => {
            let mut raw = String::new();
            let _ = req.as_reader().read_to_string(&mut raw);
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => return json(req, 400, serde_json::json!({"error": "请求格式错误"})),
            };
            // 多份配置共用一份机库库存：先把所有配置按条数合并成总需求，再算缺口
            let mut merged: Vec<fitting::FitLine> = Vec::new();
            let mut fit_count = 0i64;
            let mut total_ships = 0i64;
            if let Some(arr) = v.get("fits").and_then(|x| x.as_array()) {
                for f in arr {
                    let text = f.get("text").and_then(|x| x.as_str()).unwrap_or("");
                    let ships = f
                        .get("ships")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(1)
                        .clamp(1, 100_000);
                    let lines = fitting::parse_fit(text);
                    if lines.is_empty() {
                        continue;
                    }
                    fit_count += 1;
                    total_ships += ships;
                    fitting::merge(&mut merged, &lines, ships);
                }
            }
            if merged.is_empty() {
                // 兼容旧的单配置请求
                let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
                let ships = v
                    .get("ships")
                    .and_then(|x| x.as_i64())
                    .unwrap_or(1)
                    .clamp(1, 100_000);
                let lines = fitting::parse_fit(text);
                if lines.is_empty() {
                    return json(req, 400, serde_json::json!({"error": "请先粘贴装配配置"}));
                }
                fit_count = 1;
                total_ships = ships;
                fitting::merge(&mut merged, &lines, ships);
            }
            let parsed = merged;
            let (snap, cfg, mut names, prices, ship_types, agent) = {
                let a = state.lock().unwrap();
                (
                    a.snap.clone(),
                    a.cfg.clone(),
                    a.names.clone(),
                    a.prices.clone(),
                    a.ship_types.clone(),
                    a.agent.clone(),
                )
            };
            let snap = match snap {
                Some(s) => s,
                None => {
                    return json(
                        req,
                        400,
                        serde_json::json!({"error": "还没有资产数据，请先完成授权并刷新"}),
                    )
                }
            };
            // 名称 → type_id：先用本地缓存，缺失的再走 ESI 名称解析
            // 名称 → type_id：先用本地缓存，缺失的再走 ESI 名称解析
            let mut ids: HashMap<String, i64> = HashMap::new();
            for (id, name) in &names {
                ids.insert(name.to_ascii_lowercase(), *id);
            }
            let unknown: Vec<String> = parsed
                .iter()
                .map(|l| l.name.clone())
                .filter(|n| !ids.contains_key(&n.to_ascii_lowercase()))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            if !unknown.is_empty() {
                for (k, (id, official)) in esi::resolve_type_ids(&agent, &unknown) {
                    ids.insert(k, id);
                    names.entry(id).or_insert(official);
                }
            }

            let (flag, label) = fitting::confidential_hangar(&cfg.hangar_names);
            let stock = fitting::confidential_stock(&snap, &ship_types, &flag);
            let price_map: HashMap<i64, f64> = prices
                .iter()
                .map(|(k, p)| (*k, p.value()))
                .filter(|(_, v)| *v > 0.0)
                .collect();
            let (mut items, missing) =
                fitting::shortage(&parsed, 1, &ids, &stock, &price_map, &names);

            // 新出现的物品本地没有报价，临时查一次 Jita 价格
            let no_price: Vec<i64> = items
                .iter()
                .filter(|i| i.buy > 0 && i.price <= 0.0)
                .map(|i| i.type_id)
                .collect();
            if !no_price.is_empty() {
                if let Ok(extra) = esi::fetch_prices(&agent, cfg.region_id, &no_price) {
                    for it in items.iter_mut() {
                        if it.price <= 0.0 {
                            if let Some(p) = extra.get(&it.type_id) {
                                let value = p.value();
                                if value > 0.0 {
                                    it.price = value;
                                    it.total = value * it.buy as f64;
                                }
                            }
                        }
                    }
                }
            }

            let total: f64 = items.iter().map(|i| i.total).sum();
            let buy_kinds = items.iter().filter(|i| i.buy > 0).count();
            json(
                req,
                200,
                serde_json::json!({
                    "ok": true,
                    "hangar": label,
                    "ships": total_ships,
                    "fits": fit_count,
                    "items": items,
                    "missing": missing,
                    "total": total,
                    "buy_kinds": buy_kinds,
                    "kinds": items.len(),
                }),
            )
        }
        ("GET", "/api/doctrine") => match build_doctrine(&state) {
            Ok(v) => json(req, 200, v),
            Err(e) => json(req, 400, serde_json::json!({"error": e})),
        },
        ("POST", "/api/doctrine") => {
            let mut raw = String::new();
            let _ = req.as_reader().read_to_string(&mut raw);
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => return json(req, 400, serde_json::json!({"error": "请求格式错误"})),
            };
            if let Some(arr) = v.get("configs").and_then(|x| x.as_array()) {
                let ts = now();
                let mut list = Vec::new();
                for (i, item) in arr.iter().enumerate() {
                    let text = item
                        .get("text")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let mut ship_name = item
                        .get("ship_name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if ship_name.is_empty() {
                        ship_name = doctrine::hull_from_text(&text).unwrap_or_default();
                    }
                    let count = item
                        .get("count")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(1)
                        .clamp(1, 10_000);
                    let id = item
                        .get("id")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("c{ts}{i}"));
                    let name = item
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    list.push(doctrine::FitConfig {
                        id,
                        name: if name.is_empty() {
                            ship_name.clone()
                        } else {
                            name
                        },
                        ship_name,
                        type_id: item.get("type_id").and_then(|x| x.as_i64()).unwrap_or(0),
                        count,
                        text,
                    });
                }
                {
                    let mut a = state.lock().unwrap();
                    a.doctrine.configs = list;
                    a.store.save("doctrine.json", &a.doctrine);
                }
            }
            match build_doctrine(&state) {
                Ok(v) => json(req, 200, v),
                Err(e) => json(req, 400, serde_json::json!({"error": e})),
            }
        }
        ("GET", "/api/tax") => {
            let a = state.lock().unwrap();
            let report = tax::build(&a.tax, &a.tax_people, &a.names);
            let mut v = serde_json::to_value(report).unwrap_or(serde_json::json!({}));
            if let Some(o) = v.as_object_mut() {
                o.insert("fetching".into(), serde_json::json!(a.tax_fetching));
                o.insert("next_fetch".into(), serde_json::json!(a.tax_next));
                o.insert("authed".into(), serde_json::json!(a.tokens.is_some()));
                o.insert("has_snapshot".into(), serde_json::json!(a.snap.is_some()));
                o.insert("now".into(), serde_json::json!(now()));
            }
            json(req, 200, v)
        }
        ("POST", "/api/tax/refresh") => {
            let (authed, fetching, next) = {
                let a = state.lock().unwrap();
                (a.tokens.is_some(), a.tax_fetching, a.tax_next)
            };
            if !authed {
                return json(req, 400, serde_json::json!({"error": "请先完成 EVE 授权"}));
            }
            if next > now() {
                return json(
                    req,
                    200,
                    serde_json::json!({
                        "ok": true, "skipped": true, "next_fetch": next,
                        "message": "钱包流水有缓存周期，请稍后再同步"
                    }),
                );
            }
            if !fetching {
                // 手动同步做全量重扫，能补回之前漏掉的流水
                let s2 = state.clone();
                std::thread::spawn(move || do_tax_refresh(s2, true));
            }
            json(req, 200, serde_json::json!({"ok": true, "next_fetch": next}))
        }
        ("POST", "/api/tax/people") => {
            let mut raw = String::new();
            let _ = req.as_reader().read_to_string(&mut raw);
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => return json(req, 400, serde_json::json!({"error": "请求格式错误"})),
            };
            let action = v.get("action").and_then(|x| x.as_str()).unwrap_or("save");
            let mut a = state.lock().unwrap();
            if action == "delete" {
                let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
                a.tax_people.persons.retain(|p| p.id != id);
            } else {
                let name = v
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    return json(req, 400, serde_json::json!({"error": "成员名称不能为空"}));
                }
                let mut chars: Vec<i64> = v
                    .get("characters")
                    .and_then(|x| x.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_i64())
                            .filter(|x| *x > 0)
                            .collect()
                    })
                    .unwrap_or_default();
                chars.sort_unstable();
                chars.dedup();
                if chars.is_empty() {
                    return json(req, 400, serde_json::json!({"error": "请至少选择一个角色"}));
                }
                let id = v
                    .get("id")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("p{}", now()));
                // 一个角色只能归属一个"人"，从其它成员里移除
                for p in a.tax_people.persons.iter_mut() {
                    if p.id != id {
                        p.characters.retain(|c| !chars.contains(c));
                    }
                }
                a.tax_people.persons.retain(|p| p.id == id || !p.characters.is_empty());
                if let Some(p) = a.tax_people.persons.iter_mut().find(|p| p.id == id) {
                    p.name = name;
                    p.characters = chars;
                } else {
                    a.tax_people.persons.push(store::Person {
                        id,
                        name,
                        characters: chars,
                    });
                }
            }
            let cfg = a.tax_people.clone();
            a.store.save("tax_people.json", &cfg);
            json(req, 200, serde_json::json!({"ok": true}))
        }
        ("POST", "/api/settings") => {
            let mut raw = String::new();
            let _ = req.as_reader().read_to_string(&mut raw);
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => return json(req, 400, serde_json::json!({"error": "请求格式错误"})),
            };
            let mut a = state.lock().unwrap();
            if let Some(id) = v.get("client_id").and_then(|x| x.as_str()) {
                a.cfg.client_id = id.trim().to_string();
            }
            if let Some(sec) = v.get("client_secret").and_then(|x| x.as_str()) {
                if !sec.trim().is_empty() {
                    a.cfg.client_secret = sec.trim().to_string();
                }
            }
            if let Some(m) = v.get("refresh_minutes").and_then(|x| x.as_u64()) {
                a.cfg.refresh_minutes = m.clamp(5, 1440);
                let last = a.snap.as_ref().map(|s| s.fetched_at).unwrap_or(0);
                a.next_fetch = last + (a.cfg.refresh_minutes as i64) * 60;
            }
            if let Some(items) = v.get("hangar_names").and_then(|x| x.as_array()) {
                let defaults = store::default_hangar_names();
                let mut names = Vec::with_capacity(7);
                for i in 0..7 {
                    let custom = items
                        .get(i)
                        .and_then(|x| x.as_str())
                        .map(|s| s.trim())
                        .unwrap_or("");
                    if custom.is_empty() {
                        names.push(defaults[i].clone());
                    } else {
                        names.push(custom.chars().take(20).collect());
                    }
                }
                a.cfg.hangar_names = names;
            }
            let cfg = a.cfg.clone();
            a.store.save("config.json", &cfg);
            let ok = cfg.configured();
            json(req, 200, serde_json::json!({"ok": true, "configured": ok}))
        }
        ("POST", "/api/logout") => {
            let mut a = state.lock().unwrap();
            a.tokens = None;
            a.snap = None;
            a.next_fetch = 0;
            a.error = None;
            a.auth_pending = false;
            a.auth_error = None;
            a.oauth_state.clear();
            let empty = Tokens::default();
            a.store.save("tokens.json", &empty);
            a.store.save("snapshot.json", &Snapshot::default());
            json(req, 200, serde_json::json!({"ok": true}))
        }
        ("POST", "/api/refresh") => {
            let (configured, authed, refreshing) = {
                let a = state.lock().unwrap();
                (a.cfg.configured(), a.tokens.is_some(), a.refreshing)
            };
            if !configured {
                return json(req, 400, serde_json::json!({"error": "请先填写 ESI 应用信息"}));
            }
            if !authed {
                return json(req, 400, serde_json::json!({"error": "请先完成 EVE 授权"}));
            }
            if !refreshing {
                // 手动刷新时强制重新拉取舰船自定义名
                state
                    .lock()
                    .unwrap()
                    .store
                    .save("ship_names_at.json", &0i64);
                let s2 = state.clone();
                std::thread::spawn(move || do_refresh(s2));
            }
            json(req, 200, serde_json::json!({"ok": true}))
        }
        ("GET", "/auth/start") => {
            let (client_id, st) = {
                let mut a = state.lock().unwrap();
                if a.cfg.client_id.trim().is_empty() || a.cfg.client_secret.trim().is_empty() {
                    return redirect(req, "/?setup=1");
                }
                let st = random_state();
                a.oauth_state = st.clone();
                a.auth_pending = false;
                a.auth_error = None;
                (a.cfg.client_id.clone(), st)
            };
            let url = esi::authorize_url(&client_id, &redirect_uri(), &st);
            redirect(req, &url)
        }
        ("GET", "/auth/callback") => {
            let code = query.get("code").cloned().unwrap_or_default();
            let st = query.get("state").cloned().unwrap_or_default();
            let err = query.get("error_description").cloned().unwrap_or_default();
            if !err.is_empty() {
                return auth_result(req, false, &format!("授权被拒绝：{err}"));
            }
            if code.is_empty() {
                return auth_result(req, false, "回调缺少授权码");
            }
            let cfg = {
                let mut a = state.lock().unwrap();
                if a.oauth_state.is_empty() || st != a.oauth_state {
                    return auth_result(req, false, "state 校验失败，请重新授权");
                }
                a.auth_pending = true;
                a.auth_error = None;
                a.cfg.clone()
            };

            // 立即返回：换取令牌与资产刷新全部放到后台线程
            auth_pending_page(req);

            let st2 = state.clone();
            std::thread::spawn(move || {
                let agent = esi::sso_agent();
                match esi::exchange_code(
                    &agent,
                    &cfg.client_id,
                    &cfg.client_secret,
                    &code,
                ) {
                    Ok(tokens) => {
                        {
                            let mut a = st2.lock().unwrap();
                            a.store.save("tokens.json", &tokens);
                            a.store.log("授权成功，凭据已保存");
                            a.tokens = Some(tokens);
                            a.error = None;
                            a.auth_pending = false;
                            a.auth_error = None;
                            a.next_fetch = 0;
                        }
                        do_refresh(st2);
                    }
                    Err(e) => {
                        let mut a = st2.lock().unwrap();
                        a.store.log(&format!("授权失败: {e}"));
                        a.auth_pending = false;
                        a.auth_error = Some(e);
                    }
                }
            });
        }
        _ => respond(req, 404, "text/plain; charset=utf-8", "not found".into()),
    }
}

/// 回调页：立即返回，页面轮询授权结果，成功即跳转到主页
fn auth_pending_page(req: Request) {
    let html = "<!doctype html><meta charset=\"utf-8\"><title>授权中</title>\
    <body style=\"margin:0;height:100vh;display:flex;align-items:center;justify-content:center;\
    background:#070a11;color:#e6ebf4;font-family:system-ui,'Microsoft YaHei',sans-serif\">\
    <div style=\"text-align:center;max-width:520px;padding:0 24px\">\
    <div id=\"spinner\" style=\"width:34px;height:34px;margin:0 auto 18px;border-radius:50%;\
    border:3px solid rgba(56,189,248,.2);border-top-color:#38bdf8;animation:spin 1s linear infinite\"></div>\
    <style>@keyframes spin{to{transform:rotate(360deg)}}</style>\
    <div id=\"msg\" style=\"font-size:16px;color:#cfeeff\">授权成功，正在保存凭据…</div>\
    <div id=\"sub\" style=\"font-size:12px;color:#8c99b0;margin-top:10px;line-height:1.8\">\
    凭据保存后会自动进入资产总览，资产拉取在后台进行。</div>\
    <div style=\"margin-top:20px\">\
    <a id=\"retry\" href=\"/auth/start\" style=\"display:none;padding:8px 16px;border-radius:8px;\
    background:rgba(56,189,248,.16);border:1px solid rgba(56,189,248,.4);color:#cfeeff;text-decoration:none;margin-right:14px\">重新授权</a>\
    <a href=\"/\" style=\"color:#38bdf8;text-decoration:none;font-size:13px\">返回资产总览 →</a>\
    </div></div>\
    <script>\
    var t0 = Date.now();\
    function stop(t){document.getElementById('spinner').style.display='none';\
      document.getElementById('retry').style.display='inline-block';\
      document.getElementById('msg').textContent=t;document.getElementById('msg').style.color='#fb7185';}\
    async function poll(){\
      try{\
        var r = await fetch('/api/status',{cache:'no-store'});\
        var s = await r.json();\
        if(s.authed){document.getElementById('msg').textContent='凭据已保存，正在进入…';\
          location.replace('/');return;}\
        if(s.auth_error){stop(s.auth_error);return;}\
      }catch(e){}\
      if(Date.now()-t0>120000){stop('授权超时，请检查网络后重试');return;}\
      setTimeout(poll,700);\
    }\
    poll();\
    </script></body>";
    respond(req, 200, "text/html; charset=utf-8", html.to_string());
}

fn auth_result(req: Request, ok: bool, msg: &str) -> () {
    let color = if ok { "#34d399" } else { "#fb7185" };
    let retry = if ok {
        String::new()
    } else {
        format!(
            "<a href=\"/auth/start\" style=\"display:inline-block;margin-right:16px;padding:8px 16px;\
             border-radius:8px;background:rgba(56,189,248,.16);border:1px solid rgba(56,189,248,.4);\
             color:#cfeeff;text-decoration:none\">重新授权</a>"
        )
    };
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>授权</title>\
         <body style=\"margin:0;height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#070a11;color:#e6ebf4;font-family:system-ui,'Microsoft YaHei',sans-serif\">\
         <div style=\"text-align:center;max-width:520px;padding:0 24px\">\
         <div style=\"font-size:19px;color:{color};margin-bottom:10px\">{}</div>\
         <div style=\"font-size:12.5px;color:#8c99b0;line-height:1.8;margin-bottom:20px\">\
         回调地址：http://localhost:{PORT}/auth/callback<br>\
         若 EVE 应用里注册的回调地址与此不一致，请在 developers.eveonline.com 修改后重试。</div>\
         <div>{}</div><a href=\"/\" style=\"color:#38bdf8;text-decoration:none;font-size:13px\">返回资产总览 →</a>\
         </div></body>",
        escape_html(msg),
        retry
    );
    respond(req, 200, "text/html; charset=utf-8", html)
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn spawn_timer(state: State) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        let due = {
            let a = state.lock().unwrap();
            a.cfg.configured()
                && a.tokens.is_some()
                && !a.refreshing
                && (a.snap.is_none() || now() >= a.next_fetch)
        };
        if due {
            let s2 = state.clone();
            std::thread::spawn(move || do_refresh(s2));
        }
    });
}

fn do_refresh(state: State) {
    {
        let mut a = state.lock().unwrap();
        if a.refreshing {
            return;
        }
        a.refreshing = true;
        a.error = None;
    }
    let result = refresh_inner(&state);
    let ok = result.is_ok();
    {
        let mut a = state.lock().unwrap();
        a.refreshing = false;
        match &result {
            Ok(()) => a.error = None,
            Err(e) => {
                a.store.log(&format!("刷新失败: {e}"));
                a.error = Some(e.clone());
                // 失败后退避 2 分钟，避免持续打 ESI
                a.next_fetch = now() + 120;
            }
        }
    }
    // 资产刷新成功后顺带同步纳税流水（纳税数据随资产自动刷新，内部有 ESI 缓存间隔限制）
    if ok {
        let s2 = state.clone();
        std::thread::spawn(move || do_tax_refresh(s2, false));
    }
}

fn build_doctrine(state: &State) -> Result<serde_json::Value, String> {
    let (snap, mut names, mut cfg_list, agent, dir, flags, label, tokens, cfg) = {
        let a = state.lock().unwrap();
        let snap = a
            .snap
            .clone()
            .ok_or_else(|| "还没有资产数据，请先完成授权并刷新".to_string())?;
        let (flags, label) = doctrine::doctrine_hangars(&a.cfg.hangar_names);
        (
            snap,
            a.names.clone(),
            a.doctrine.configs.clone(),
            a.agent.clone(),
            a.store.dir.clone(),
            flags,
            label,
            a.tokens.clone(),
            a.cfg.clone(),
        )
    };

    // 武器弹药类型集合：把弹药从装备差异里分离出来单独展示
    let mut ammo_ids: HashSet<i64> = {
        let a = state.lock().unwrap();
        a.store
            .load::<Vec<i64>>("ammo_types.json")
            .into_iter()
            .collect()
    };
    if ammo_ids.is_empty() {
        if let Ok(v) = esi::fetch_ammo_types(&agent) {
            if !v.is_empty() {
                ammo_ids = v.iter().copied().collect();
                state
                    .lock()
                    .unwrap()
                    .store
                    .save("ammo_types.json", &v);
            }
        }
    }

    let mut ids: HashMap<String, i64> = names
        .iter()
        .map(|(id, n)| (n.to_ascii_lowercase(), *id))
        .collect();

    // 船体名与配置里的装备名统一解析
    let mut unknown: Vec<String> = Vec::new();
    for c in &cfg_list {
        let ship = c.ship_name.trim();
        if c.type_id <= 0 && !ship.is_empty() && !ids.contains_key(&ship.to_ascii_lowercase()) {
            unknown.push(ship.to_string());
        }
        for l in doctrine::parse_body(&c.text) {
            if !ids.contains_key(&l.name.to_ascii_lowercase()) {
                unknown.push(l.name.clone());
            }
        }
    }
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        for (k, (id, official)) in esi::resolve_type_ids(&agent, &unknown) {
            ids.insert(k, id);
            names.entry(id).or_insert(official);
        }
    }
    for c in &mut cfg_list {
        if c.type_id <= 0 {
            if let Some(&id) = ids.get(&c.ship_name.trim().to_ascii_lowercase()) {
                c.type_id = id;
            }
        }
    }

    // 收集需要属性的类型：配置里的装备 + 船上实际装着的装备
    let hull_ids: HashSet<i64> = cfg_list.iter().map(|c| c.type_id).filter(|x| *x > 0).collect();
    let ship_ids: HashSet<i64> = snap
        .assets
        .iter()
        .filter(|a| flags.iter().any(|f| a.location_flag == *f) && hull_ids.contains(&a.type_id))
        .map(|a| a.item_id)
        .collect();
    let mut needed: HashSet<i64> = HashSet::new();
    for c in &cfg_list {
        for l in doctrine::parse_body(&c.text) {
            if let Some(&id) = ids.get(&l.name.to_ascii_lowercase()) {
                needed.insert(id);
            }
        }
    }
    for a in &snap.assets {
        if a.location_type == "item" && ship_ids.contains(&a.location_id) {
            needed.insert(a.type_id);
        }
    }

    let attrs = sde::load_attributes(&dir, &agent, &needed);

    // 舰船自定义名称（ESI assets/names）：本地缓存，随资产刷新周期一起更新
    let (mut item_names, names_at): (HashMap<i64, String>, i64) = {
        let a = state.lock().unwrap();
        (
            a.store.load("ship_names.json"),
            a.store.load("ship_names_at.json"),
        )
    };
    let stale = names_at <= 0 || now() - names_at > (cfg.refresh_minutes.max(1) as i64) * 60;
    // 过期时全量重新拉取（改名后能更新），否则只补缺失的
    let wanted_names: Vec<i64> = if stale {
        ship_ids.iter().copied().collect()
    } else {
        ship_ids
            .iter()
            .cloned()
            .filter(|id| !item_names.contains_key(id))
            .collect()
    };
    if !wanted_names.is_empty() {
        let mut tokens = tokens;
        if let Some(tk) = tokens.as_mut() {
            if tk.expires_at <= now() + 60 && !tk.refresh_token.is_empty() {
                if let Ok(fresh) = esi::refresh_token(
                    &agent,
                    &cfg.client_id,
                    &cfg.client_secret,
                    &tk.refresh_token,
                ) {
                    *tk = fresh;
                    let mut a = state.lock().unwrap();
                    a.store.save("tokens.json", tk);
                    a.tokens = Some(tk.clone());
                }
            }
        }
        if let Some(tk) = tokens.as_ref().map(|t| t.access_token.clone()).filter(|t| !t.is_empty()) {
            if snap.corp_id > 0 {
                if let Ok(got) =
                    esi::fetch_asset_names(&agent, snap.corp_id, &tk, &wanted_names)
                {
                    if !got.is_empty() {
                        item_names.extend(got);
                        let a = state.lock().unwrap();
                        a.store.save("ship_names.json", &item_names);
                        if stale {
                            a.store.save("ship_names_at.json", &now());
                        }
                    }
                }
            }
        }
    }

    let checks = doctrine::DoctrineStore::evaluate(
        &cfg_list, &snap, &flags, &names, &ids, &attrs, &ammo_ids, &item_names,
    );

    let history = {
        let mut a = state.lock().unwrap();
        a.doctrine.configs = cfg_list.clone();
        a.doctrine.push_history(&snap, &flags, snap.fetched_at);
        a.store.save("doctrine.json", &a.doctrine);
        a.doctrine.history.clone()
    };

    Ok(serde_json::json!({
        "ok": true,
        "hangar": label,
        "configs": cfg_list,
        "results": checks,
        "history": history,
    }))
}

fn refresh_inner(state: &State) -> Result<(), String> {
    let (cfg, tokens, agent) = {
        let a = state.lock().unwrap();
        (a.cfg.clone(), a.tokens.clone(), a.agent.clone())
    };
    let mut tokens = tokens.ok_or("尚未完成 EVE 授权")?;

    if tokens.refresh_token.is_empty() {
        return Err("授权信息不完整，请重新授权".into());
    }
    if tokens.expires_at <= now() + 60 {
        let fresh = esi::refresh_token(
            &agent,
            &cfg.client_id,
            &cfg.client_secret,
            &tokens.refresh_token,
        )?;
        tokens = fresh;
        let mut a = state.lock().unwrap();
        a.store.save("tokens.json", &tokens);
        a.tokens = Some(tokens.clone());
    }

    let char_id = if tokens.character_id > 0 {
        tokens.character_id
    } else {
        esi::jwt_claims(&tokens.access_token)
            .map(|x| x.0)
            .unwrap_or(0)
    };
    if char_id == 0 {
        return Err("无法从令牌识别角色，请重新授权".into());
    }

    let (corp_id, _) = esi::character_corp(&agent, char_id)?;
    let cname = esi::corp_name(&agent, corp_id);
    let assets = esi::fetch_assets(&agent, corp_id, &tokens.access_token)?;

    let (wallets, wallet_locked) = match esi::fetch_wallets(&agent, corp_id, &tokens.access_token) {
        Ok(w) => (w, false),
        Err(e) => {
            state.lock().unwrap().store.log(&format!("钱包读取失败: {e}"));
            (Vec::new(), true)
        }
    };

    let mut names = { state.lock().unwrap().names.clone() };

    let missing_types: Vec<i64> = assets
        .iter()
        .map(|a| a.type_id)
        .filter(|t| *t > 0 && !names.contains_key(t))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if !missing_types.is_empty() {
        if let Ok(m) = esi::resolve_public_names(&agent, &missing_types) {
            names.extend(m);
        }
    }

    // 位置：location_id 不属于任何资产（空间站 / 建筑）。建筑资产是 location_type=item，
    // 因此不能按 location_type 过滤，否则会漏掉全部建筑机库。
    let item_ids: HashSet<i64> = assets.iter().map(|a| a.item_id).collect();
    let all_locs: Vec<i64> = assets
        .iter()
        .map(|a| a.location_id)
        .filter(|id| *id > 0 && !item_ids.contains(id))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let loc_ids: Vec<i64> = all_locs
        .iter()
        .cloned()
        .filter(|id| !names.contains_key(id))
        .collect();
    let (public_locs, structure_locs): (Vec<i64>, Vec<i64>) =
        loc_ids.into_iter().partition(|id| *id < 1_000_000_000_000);
    if !public_locs.is_empty() {
        if let Ok(m) = esi::resolve_public_names(&agent, &public_locs) {
            names.extend(m);
        }
        for id in &public_locs {
            names
                .entry(*id)
                .or_insert_with(|| format!("未知位置 #{id}"));
        }
    }
    for id in structure_locs {
        let name = esi::resolve_structure(&agent, id, &tokens.access_token)
            .unwrap_or_else(|| format!("建筑 #{id}"));
        names.insert(id, name);
    }

    let type_ids: Vec<i64> = assets
        .iter()
        .map(|a| a.type_id)
        .filter(|t| *t > 0)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    // 物品分类缓存：首次需要逐个查询类型分组，之后只查新出现的类型
    let mut ship_cache: ShipCache = { state.lock().unwrap().ship_cache.clone() };
    let known: HashSet<i64> = ship_cache.resolved.iter().copied().collect();
    let unresolved: Vec<i64> = type_ids
        .iter()
        .copied()
        .filter(|t| !known.contains(t))
        .collect();
    if !unresolved.is_empty() {
        let (ships, checked) = esi::resolve_ship_types(&agent, &unresolved);
        ship_cache.resolved.extend(checked);
        ship_cache.resolved.sort_unstable();
        ship_cache.resolved.dedup();
        ship_cache.ships.extend(ships);
        ship_cache.ships.sort_unstable();
        ship_cache.ships.dedup();
        state.lock().unwrap().store.save("ship_cache.json", &ship_cache);
    }
    let ship_types: HashSet<i64> = ship_cache.ships.iter().copied().collect();

    let prices = esi::fetch_prices(&agent, cfg.region_id, &type_ids)?;

    let ts = now();
    let snap = Snapshot {
        fetched_at: ts,
        corp_id,
        corp_name: cname,
        character_name: tokens.character_name.clone(),
        assets,
        wallets,
        wallet_locked,
    };
    let book = PriceBook {
        fetched_at: ts,
        region_id: cfg.region_id,
        prices: prices.clone(),
    };

    {
        let mut a = state.lock().unwrap();
        a.snap = Some(snap.clone());
        a.prices = prices;
        a.names = names.clone();
        a.ship_cache = ship_cache;
        a.ship_types = ship_types;
        a.prices_at = ts;
        a.next_fetch = ts + (a.cfg.refresh_minutes.max(1) as i64) * 60;
        a.store.save("snapshot.json", &snap);
        a.store.save("prices.json", &book);
        a.store.save("names.json", &names);
        a.store.save("ship_cache.json", &a.ship_cache);
        let (flags, _) = doctrine::doctrine_hangars(&a.cfg.hangar_names);
        a.doctrine.push_history(&snap, &flags, ts);
        a.store.save("doctrine.json", &a.doctrine);
        a.store.log(&format!(
            "刷新完成: {} 件物品, {} 个位置, {} 个舰船类型, {} 个钱包部门",
            snap.assets.len(),
            all_locs.len(),
            a.ship_types.len(),
            snap.wallets.len()
        ));
    }
    Ok(())
}

fn do_tax_refresh(state: State, full: bool) {
    let due = {
        let a = state.lock().unwrap();
        a.tokens.is_some() && !a.tax_fetching && (full || now() >= a.tax_next)
    };
    if !due {
        return;
    }
    {
        let mut a = state.lock().unwrap();
        if a.tax_fetching {
            return;
        }
        a.tax_fetching = true;
    }
    let result = tax_refresh_inner(&state, full);
    let mut a = state.lock().unwrap();
    a.tax_fetching = false;
    match result {
        Ok(n) => {
            // ESI 钱包流水缓存周期 300 秒
            a.tax_next = now() + 300;
            a.store.log(&format!("纳税流水同步完成：新增 {n} 条"));
        }
        Err(e) => {
            a.tax_next = now() + 300;
            a.store.log(&format!("纳税流水同步失败: {e}"));
        }
    }
}

/// 拉取军团钱包流水，只保留赏金税/任务税条目并归属到缴纳角色
fn tax_refresh_inner(state: &State, full: bool) -> Result<usize, String> {
    let (tokens, agent, mut archive) = {
        let a = state.lock().unwrap();
        let t = a.tokens.clone().ok_or("尚未完成 EVE 授权")?;
        (t, a.agent.clone(), a.tax.clone())
    };

    let corp_id = {
        let a = state.lock().unwrap();
        a.snap.as_ref().map(|s| s.corp_id).unwrap_or(0)
    };
    let corp_id = if corp_id > 0 {
        corp_id
    } else {
        let char_id = if tokens.character_id > 0 {
            tokens.character_id
        } else {
            esi::jwt_claims(&tokens.access_token).map(|x| x.0).unwrap_or(0)
        };
        if char_id == 0 {
            return Err("无法从令牌识别角色，请重新授权".into());
        }
        esi::character_corp(&agent, char_id)?.0
    };
    if corp_id <= 0 {
        return Err("无法确定所属军团".into());
    }
    if archive.corp_id != 0 && archive.corp_id != corp_id {
        // 换军团时把旧归档另存一份，历史数据不丢
        let bak = format!("tax_journal_{}.json", archive.corp_id);
        let old = archive.clone();
        {
            let a = state.lock().unwrap();
            a.store.save(&bak, &old);
            a.store.log(&format!("已切换军团，旧纳税归档保存为 {bak}"));
        }
        archive = TaxArchive {
            fetched_at: 0,
            corp_id,
            oldest: HashMap::new(),
            entries: Vec::new(),
        };
    }
    archive.corp_id = corp_id;
    if full {
        // 全量重扫：忽略水位，把 ESI 当前保留的流水全部重新读一遍
        archive.oldest.clear();
    }

    let mut raw: Vec<esi::RawJournal> = Vec::new();
    for division in 1..=7i64 {
        let oldest = archive.oldest.get(&division).copied().unwrap_or(0);
        match esi::fetch_wallet_journal(&agent, corp_id, division, &tokens.access_token, oldest) {
            Ok(items) => {
                if let Some(min) = items.iter().map(|x| x.id).min() {
                    let cur = archive.oldest.get(&division).copied().unwrap_or(0);
                    let next = if cur > 0 { cur.min(min) } else { min };
                    archive.oldest.insert(division, next);
                }
                raw.extend(items);
            }
            Err(e) => {
                let a = state.lock().unwrap();
                a.store
                    .log(&format!("读取钱包分部 {division} 流水失败: {e}"));
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let known_ids: HashSet<i64> = archive.entries.iter().map(|e| e.id).collect();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut fresh: Vec<esi::RawJournal> = Vec::new();
    for it in raw {
        if !seen.insert(it.id) || known_ids.contains(&it.id) {
            continue;
        }
        // 只保留税 / 费条目，归档文件不会被无关流水撑大
        if tax::classify(&it.ref_type).is_none() {
            continue;
        }
        fresh.push(it);
    }

    if fresh.is_empty() {
        archive.fetched_at = now();
        let mut a = state.lock().unwrap();
        a.tax = archive.clone();
        a.store.save("tax_journal.json", &archive);
        return Ok(0);
    }

    let mut party: HashSet<i64> = HashSet::new();
    for it in &fresh {
        if it.first_party_id > 0 {
            party.insert(it.first_party_id);
        }
        if it.second_party_id > 0 {
            party.insert(it.second_party_id);
        }
    }
    let ids: Vec<i64> = party.into_iter().collect();
    let detail = esi::resolve_names_detail(&agent, &ids);
    if detail.is_empty() && !ids.is_empty() {
        return Err("实体名称解析失败，稍后重试".into());
    }

    let mut added = 0usize;
    for it in fresh {
        let payer_id = tax::payer_of(it.first_party_id, it.second_party_id, &detail);
        archive.entries.push(TaxEntry {
            id: it.id,
            date: it.date,
            ref_type: it.ref_type,
            amount: it.amount,
            first_party_id: it.first_party_id,
            second_party_id: it.second_party_id,
            context_id: it.context_id,
            context_id_type: it.context_id_type,
            reason: it.reason,
            division: it.division,
            payer_id,
        });
        added += 1;
    }

    // 记录流水里出现过的角色名称，供"合并角色"界面选择。
    // 这里只更新 known 名单，已经在用的人员合并配置必须原样保留。
    archive.entries.sort_by(|a, b| b.date.cmp(&a.date));
    archive.fetched_at = now();

    let mut a = state.lock().unwrap();
    let mut known: HashMap<i64, String> = a
        .tax_people
        .known
        .iter()
        .map(|k| (k.id, k.name.clone()))
        .collect();
    for (id, (name, cat)) in &detail {
        if cat == "character" {
            known.insert(*id, name.clone());
        }
    }
    let mut known_vec: Vec<KnownChar> = known
        .into_iter()
        .map(|(id, name)| KnownChar { id, name })
        .collect();
    known_vec.sort_by(|x, y| x.name.cmp(&y.name));
    a.tax_people.known = known_vec;

    let people = a.tax_people.clone();
    a.tax = archive.clone();
    a.store.save("tax_journal.json", &archive);
    a.store.save("tax_people.json", &people);
    Ok(added)
}

fn random_state() -> String {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes).expect("系统随机数不可用");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_query(url: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some((_, q)) = url.split_once('?') {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let dv = urlencoding::decode(v)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| v.to_string());
                m.insert(k.to_string(), dv);
            }
        }
    }
    m
}

fn respond(req: Request, status: u16, ct: &str, body: String) {
    let header = Header::from_bytes("Content-Type", ct).unwrap();
    let cache = Header::from_bytes("Cache-Control", "no-store").unwrap();
    let resp = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(header)
        .with_header(cache);
    let _ = req.respond(resp);
}

fn json(req: Request, status: u16, v: serde_json::Value) {
    respond(req, status, "application/json; charset=utf-8", v.to_string());
}

fn redirect(req: Request, url: &str) {
    let loc = Header::from_bytes("Location", url).unwrap();
    let resp = Response::empty(StatusCode(302)).with_header(loc);
    let _ = req.respond(resp);
}

static HTML: &str = include_str!("../web/index.html");
