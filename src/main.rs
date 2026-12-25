#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod doctrine;
mod esi;
mod fitting;
mod implants;
mod characters;
mod model;
mod qdoc;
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
    tax_error: Option<String>,
    session: u64,
    tax_next: i64,
    /// 腾讯文档令牌与同步状态
    qdoc: Option<QDocTokens>,
    qdoc_error: Option<String>,
    qdoc_syncing: bool,
    qdoc_last: i64,
    qdoc_next: i64,
    qdoc_rows: usize,
    qdoc_state: String,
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
    let qdoc_tokens: Option<QDocTokens> = {
        let t: QDocTokens = store.load("qdoc_tokens.json");
        if t.authed() {
            Some(t)
        } else {
            None
        }
    };
    let qdoc_last: i64 = store.load("qdoc_last.json");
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
        tax_error: None,
        session: 0,
        tax_next,
        qdoc: qdoc_tokens,
        qdoc_error: None,
        qdoc_syncing: false,
        qdoc_last,
        qdoc_next: 0,
        qdoc_rows: 0,
        qdoc_state: String::new(),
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
                "fit_sites": a.snap.as_ref().map(|snap| {
                    let (flag, _) = fitting::confidential_hangar(&a.cfg.hangar_names);
                    fitting::hangar_roots(snap, &flag).into_keys()
                        .map(|id| (id, a.names.get(&id).cloned().unwrap_or_else(|| id.to_string())))
                        .collect::<HashMap<_, _>>()
                }),
                "item_count": a.snap.as_ref().map(|s| s.assets.len()).unwrap_or(0),
                "wallet_locked": a.snap.as_ref().map(|s| s.wallet_locked).unwrap_or(false),
                "client_id": a.cfg.client_id,
                "hangar_names": a.cfg.hangar_names,
                "callback_url": redirect_uri(),
                "prices_at": a.prices_at,
                "tax_next": a.tax_next,
                "tax_fetching": a.tax_fetching,
                "tax_error": a.tax_error,
                "tax_fetched_at": a.tax.fetched_at,
                "tax_entries": a.tax.entries.len(),
                "qdoc_client_id": a.cfg.qdoc_client_id,
                "qdoc_redirect_uri": a.cfg.qdoc_redirect_uri,
                "qdoc_encoded_id": a.cfg.qdoc_encoded_id,
                "qdoc_sheet_id": a.cfg.qdoc_sheet_id,
                "qdoc_enabled": a.cfg.qdoc_enabled,
                "qdoc_configured": !a.cfg.qdoc_client_id.trim().is_empty()
                    && !a.cfg.qdoc_client_secret.trim().is_empty()
                    && !a.cfg.qdoc_sheet_id.trim().is_empty(),
                "qdoc_authed": a.qdoc.is_some(),
                "qdoc_syncing": a.qdoc_syncing,
                "qdoc_last": a.qdoc_last,
                "qdoc_next": a.qdoc_next,
                "qdoc_rows": a.qdoc_rows,
                "qdoc_error": a.qdoc_error,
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
            let count_ok = |f: &serde_json::Value| f.get("ships").is_none_or(|x|
                x.as_i64().is_some_and(|n| (1..=100_000).contains(&n)));
            if !count_ok(&v) || v["fits"].as_array().is_some_and(|arr| !arr.iter().all(count_ok)) {
                return json(req, 400, serde_json::json!({"error": "每份配置数量必须是 1 到 100000 的整数"}));
            }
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
            if !valid_demand(&merged) {
                return json(req, 400, serde_json::json!({"error": "需求数量过大，请检查配置"}));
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
            let (flag, mut label) = fitting::confidential_hangar(&cfg.hangar_names);
            let sites = fitting::hangar_roots(&snap, &flag);
            let roots = match v.get("site_id").and_then(|x| x.as_i64()) {
                Some(0) => {
                    label.push_str(" · 不抵扣库存");
                    &[][..]
                }
                Some(id) if sites.contains_key(&id) => {
                    let site = names.get(&id).cloned().unwrap_or_else(|| id.to_string());
                    label.push_str(&format!(" · {site}"));
                    sites[&id].as_slice()
                }
                None if v.get("site_id").is_none() && sites.len() == 1 =>
                    sites.values().next().unwrap().as_slice(),
                _ => return json(req, 400, serde_json::json!({"error": "请选择有效的装配地点后重新计算"})),
            };
            let stock = fitting::confidential_stock(&snap, &ship_types, roots);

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
                        .unwrap_or_else(|| format!("c{ts}{i}{}", random_state()));
                    let name = item
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if ship_name.is_empty() || !valid_demand(&doctrine::parse_body(&text)) {
                        return json(req, 400, serde_json::json!({"error": "请检查船体名称和装备数量"}));
                    }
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
                    if a.snap.is_none() {
                        return json(req, 400, serde_json::json!({"error": "请先刷新资产"}));
                    }
                    let mut updated = a.doctrine.clone();
                    updated.configs = list;
                    if let Err(e) = a.store.try_save("doctrine.json", &updated) {
                        return json(req, 500, serde_json::json!({"error": e}));
                    }
                    a.doctrine = updated;
                }
            }
            match build_doctrine(&state) {
                Ok(v) => json(req, 200, v),
                Err(e) => json(req, 400, serde_json::json!({"error": e})),
            }
        }
        ("GET", "/api/tax") => {
            let a = state.lock().unwrap();
            let empty = TaxArchive::default();
            let archive = if a.snap.as_ref().is_some_and(|s| s.corp_id == a.tax.corp_id) {
                &a.tax
            } else { &empty };
            let report = tax::build(archive, &a.tax_people, &a.names);
            let mut v = serde_json::to_value(report).unwrap_or(serde_json::json!({}));
            if let Some(o) = v.as_object_mut() {
                o.insert("error".into(), serde_json::json!(a.tax_error));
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
            let original = a.tax_people.clone();
            if action == "replace" {
                let Ok(mut persons) = serde_json::from_value::<Vec<Person>>(v["persons"].clone()) else {
                    return json(req, 400, serde_json::json!({"error": "成员配置格式错误"}));
                };
                if let Err(e) = tax::validate_people(&mut persons) {
                    return json(req, 400, serde_json::json!({"error": e}));
                }
                a.tax_people.persons = persons;
            } else if action == "delete" {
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
                    .unwrap_or_else(|| format!("p{}", random_state()));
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
            if let Err(e) = a.store.try_save("tax_people.json", &a.tax_people) {
                a.tax_people = original;
                return json(req, 500, serde_json::json!({"error": e}));
            }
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
            if a.qdoc_syncing && v.as_object().is_some_and(|o| o.keys().any(|k| k.starts_with("qdoc_"))) {
                return json(req, 409, serde_json::json!({"error": "腾讯文档同步中，请稍后修改设置"}));
            }
            let original = (a.cfg.clone(), a.next_fetch, a.qdoc_next);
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
            // 腾讯文档同步配置
            if let Some(x) = v.get("qdoc_client_id").and_then(|x| x.as_str()) {
                a.cfg.qdoc_client_id = x.trim().to_string();
            }
            if let Some(x) = v.get("qdoc_client_secret").and_then(|x| x.as_str()) {
                if !x.trim().is_empty() {
                    a.cfg.qdoc_client_secret = x.trim().to_string();
                }
            }
            if let Some(x) = v.get("qdoc_redirect_uri").and_then(|x| x.as_str()) {
                a.cfg.qdoc_redirect_uri = x.trim().to_string();
            }
            if let Some(x) = v.get("qdoc_encoded_id").and_then(|x| x.as_str()) {
                let id = x.trim().to_string();
                if id != a.cfg.qdoc_encoded_id {
                    a.cfg.qdoc_book_id.clear();
                }
                a.cfg.qdoc_encoded_id = id;
            }
            if let Some(x) = v.get("qdoc_sheet_id").and_then(|x| x.as_str()) {
                a.cfg.qdoc_sheet_id = x.trim().to_string();
            }
            if let Some(b) = v.get("qdoc_enabled").and_then(|x| x.as_bool()) {
                a.cfg.qdoc_enabled = b;
                if b {
                    a.qdoc_next = 0;
                }
            }
            let cfg = a.cfg.clone();
            if let Err(e) = a.store.try_save("config.json", &cfg) {
                (a.cfg, a.next_fetch, a.qdoc_next) = original;
                return json(req, 500, serde_json::json!({"error": e}));
            }
            let ok = cfg.configured();
            json(req, 200, serde_json::json!({"ok": true, "configured": ok}))
        }
        ("GET", "/qdoc/auth") => {
            let (cid, ruri, has_secret) = {
                let a = state.lock().unwrap();
                (
                    a.cfg.qdoc_client_id.clone(),
                    a.cfg.qdoc_redirect_uri.clone(),
                    !a.cfg.qdoc_client_secret.trim().is_empty(),
                )
            };
            if cid.is_empty() || !has_secret || ruri.is_empty() {
                return json(
                    req,
                    400,
                    serde_json::json!({"error": "请先填写腾讯文档 Client ID、Secret 与 HTTPS 回调地址"}),
                );
            }
            let st = random_state();
            {
                let mut a = state.lock().unwrap();
                a.qdoc_state = st.clone();
            }
            let url = qdoc::authorize_url(&cid, &ruri, &st);
            redirect(req, &url)
        }
        ("GET", "/qdoc/callback") => {
            let code = query.get("code").cloned().unwrap_or_default();
            let st = query.get("state").cloned().unwrap_or_default();
            let err = query.get("error_description").cloned().unwrap_or_default();
            if !err.is_empty() {
                return qdoc_result(req, false, &format!("授权失败：{err}"));
            }
            if code.is_empty() {
                return qdoc_result(req, false, "回调缺少 code 参数");
            }
            let (cid, secret, ruri, expected) = {
                let a = state.lock().unwrap();
                (
                    a.cfg.qdoc_client_id.clone(),
                    a.cfg.qdoc_client_secret.clone(),
                    a.cfg.qdoc_redirect_uri.clone(),
                    a.qdoc_state.clone(),
                )
            };
            if expected.is_empty() || st != expected {
                return qdoc_result(req, false, "state 校验失败，请重新发起授权");
            }
            match qdoc::exchange_code(&qdoc::agent(), &cid, &secret, &ruri, &code) {
                Ok(t) => {
                    {
                        let mut a = state.lock().unwrap();
                        a.store.save("qdoc_tokens.json", &t);
                        a.qdoc = Some(t);
                        a.qdoc_error = None;
                        a.qdoc_next = 0;
                        a.qdoc_state.clear();
                    }
                    qdoc_result(req, true, "腾讯文档授权成功，稍后会自动同步")
                }
                Err(e) => qdoc_result(req, false, &e),
            }
        }
        ("POST", "/qdoc/code") => {
            let mut raw = String::new();
            let _ = req.as_reader().read_to_string(&mut raw);
            let input = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("code").and_then(|x| x.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            if input.contains('?') {
                let params = parse_query(input.trim().split('#').next().unwrap_or(""));
                let a = state.lock().unwrap();
                if a.qdoc_state.is_empty() || params.get("state") != Some(&a.qdoc_state) {
                    return json(req, 400, serde_json::json!({"error": "state 校验失败，请重新授权"}));
                }
            }
            let code = extract_qdoc_code(&input);
            if code.is_empty() {
                return json(req, 400, serde_json::json!({"error": "缺少授权码 code"}));
            }
            let (cid, secret, ruri) = {
                let a = state.lock().unwrap();
                (
                    a.cfg.qdoc_client_id.clone(),
                    a.cfg.qdoc_client_secret.clone(),
                    a.cfg.qdoc_redirect_uri.clone(),
                )
            };
            if cid.is_empty() || secret.is_empty() || ruri.is_empty() {
                return json(req, 400, serde_json::json!({"error": "请先保存腾讯文档应用配置"}));
            }
            match qdoc::exchange_code(&qdoc::agent(), &cid, &secret, &ruri, &code) {
                Ok(t) => {
                    let mut a = state.lock().unwrap();
                    a.store.save("qdoc_tokens.json", &t);
                    a.qdoc = Some(t);
                    a.qdoc_state.clear();
                    a.qdoc_error = None;
                    a.qdoc_next = 0;
                    json(req, 200, serde_json::json!({"ok": true}))
                }
                Err(e) => json(req, 400, serde_json::json!({"error": e})),
            }
        }
        ("POST", "/qdoc/sync") => {
            let (authed, syncing) = {
                let a = state.lock().unwrap();
                (a.qdoc.is_some(), a.qdoc_syncing)
            };
            if !authed {
                return json(req, 400, serde_json::json!({"error": "尚未授权腾讯文档"}));
            }
            if !syncing {
                let s2 = state.clone();
                std::thread::spawn(move || do_qdoc_sync(s2, true));
            }
            json(req, 200, serde_json::json!({"ok": true}))
        }
        ("GET", "/qdoc/preview") => {
            let a = state.lock().unwrap();
            let snap = match &a.snap {
                Some(s) => s,
                None => return json(req, 400, serde_json::json!({"error": "还没有资产数据，请先刷新"})),
            };
            let flag = qdoc_hangar_flag(&a.cfg.hangar_names);
            let rows = model::hangar_item_totals(snap, &a.names, &flag);
            let list: Vec<serde_json::Value> = rows
                .iter()
                .map(|(n, q)| serde_json::json!([n, q]))
                .collect();
            json(
                req,
                200,
                serde_json::json!({"hangar": flag, "count": rows.len(), "rows": list}),
            )
        }
        ("POST", "/api/logout") => {
            let mut a = state.lock().unwrap();
            if let Err(e) = a.store.try_save("tokens.json", &Tokens::default()) {
                return json(req, 500, serde_json::json!({"error": e}));
            }
            a.session += 1;
            a.tokens = None;
            a.tax_error = None;
            a.snap = None;
            a.next_fetch = 0;
            a.error = None;
            a.auth_pending = false;
            a.auth_error = None;
            a.oauth_state.clear();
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
                if a.auth_pending {
                    return auth_result(req, false, "授权正在处理中");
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
                            if a.oauth_state != st { return; }
                            a.oauth_state.clear();
                            if let Err(e) = a.store.try_save("tokens.json", &tokens) {
                                a.auth_pending = false;
                                a.auth_error = Some(e);
                                return;
                            }
                            a.session += 1;
                            a.store.log("授权成功，凭据已保存");
                            if a.tokens.as_ref().map(|t| t.character_id) != Some(tokens.character_id) {
                                a.snap = None;
                                a.store.save("snapshot.json", &Snapshot::default());
                            }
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
                        if a.oauth_state != st { return; }
                        a.oauth_state.clear();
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
        if(s.authed && !s.auth_pending && !s.auth_error){document.getElementById('msg').textContent='凭据已保存，正在进入…';\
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
                && now() >= a.next_fetch
        };
        if due {
            let s2 = state.clone();
            std::thread::spawn(move || do_refresh(s2));
        }
        // 腾讯文档：跟随资产刷新周期同步机密机库清单
        let qdoc_due = {
            let a = state.lock().unwrap();
            a.cfg.qdoc_enabled
                && a.qdoc.is_some()
                && !a.qdoc_syncing
                && a.snap.is_some() && !due && !a.refreshing && a.error.is_none()
                && now() >= a.qdoc_next
        };
        if qdoc_due {
            let s2 = state.clone();
            std::thread::spawn(move || do_qdoc_sync(s2, false));
        }
    });
}

fn do_qdoc_sync(state: State, manual: bool) {
    {
        let mut a = state.lock().unwrap();
        if a.qdoc_syncing || (!manual && !a.cfg.qdoc_enabled) {
            return;
        }
        a.qdoc_syncing = true;
        a.qdoc_error = None;
    }
    let result = qdoc_sync_inner(&state);
    let mut a = state.lock().unwrap();
    a.qdoc_syncing = false;
    match result {
        Ok(n) => {
            a.qdoc_rows = n;
            a.qdoc_last = now();
            a.qdoc_next = now() + (a.cfg.refresh_minutes.max(5) as i64) * 60;
            a.qdoc_error = None;
            a.store.save("qdoc_last.json", &a.qdoc_last);
            let msg = format!("腾讯文档同步完成：{n} 行");
            a.store.log(&msg);
        }
        Err(e) => {
            a.qdoc_next = now() + 300;
            a.qdoc_error = Some(e.clone());
            a.store.log(&format!("腾讯文档同步失败: {e}"));
        }
    }
}

fn qdoc_sync_inner(state: &State) -> Result<usize, String> {
    let (snap, names, mut cfg, mut tokens) = {
        let a = state.lock().unwrap();
        let snap = a.snap.clone().ok_or_else(|| "还没有资产数据".to_string())?;
        let tokens = a
            .qdoc
            .clone()
            .ok_or_else(|| "尚未授权腾讯文档".to_string())?;
        (snap, a.names.clone(), a.cfg.clone(), tokens)
    };
    if cfg.qdoc_client_id.trim().is_empty() || cfg.qdoc_client_secret.trim().is_empty() {
        return Err("未配置腾讯文档 Client ID / Secret".into());
    }
    if cfg.qdoc_sheet_id.trim().is_empty() {
        return Err("未配置工作表 ID".into());
    }
    let agent = qdoc::agent();

    if !tokens.valid() {
        if tokens.refresh_token.is_empty() {
            return Err("腾讯文档令牌已过期且没有 refresh_token，请重新授权".into());
        }
        tokens = qdoc::refresh(
            &agent,
            &cfg.qdoc_client_id,
            &cfg.qdoc_client_secret,
            &tokens.refresh_token,
            &tokens.open_id,
        )?;
        let mut a = state.lock().unwrap();
        a.store.save("qdoc_tokens.json", &tokens);
        a.qdoc = Some(tokens.clone());
    }

    if cfg.qdoc_book_id.trim().is_empty() {
        let encoded = cfg.qdoc_encoded_id.trim();
        if encoded.is_empty() {
            return Err("未配置文档 ID（链接里的 DQ... 部分）".into());
        }
        let book = qdoc::convert_book_id(&agent, &cfg.qdoc_client_id, &tokens, encoded)?;
        cfg.qdoc_book_id = book;
        let mut a = state.lock().unwrap();
        a.cfg.qdoc_book_id = cfg.qdoc_book_id.clone();
        a.store.save("config.json", &a.cfg);
    }

    let flag = qdoc_hangar_flag(&cfg.hangar_names);
    let rows = model::hangar_item_totals(&snap, &names, &flag);
    if rows.is_empty() {
        return Err(format!("{flag} 机库没有可同步的物品"));
    }
    let target = format!("{}!{}", cfg.qdoc_book_id, cfg.qdoc_sheet_id.trim());
    let mut sizes: HashMap<String, usize> = state.lock().unwrap().store.load("qdoc_sizes.json");
    let previous = sizes.get(&target).copied().unwrap_or(1000);
    sizes.insert(target.clone(), previous.max(rows.len()));
    state.lock().unwrap().store.try_save("qdoc_sizes.json", &sizes)?;
    qdoc::sync_rows(
        &agent,
        &cfg.qdoc_client_id,
        &tokens,
        &cfg.qdoc_book_id,
        cfg.qdoc_sheet_id.trim(),
        &rows,
        previous,
    )?;
    sizes.insert(target, rows.len());
    state.lock().unwrap().store.try_save("qdoc_sizes.json", &sizes)?;
    Ok(rows.len())
}

/// 机密机库对应的分区标记：优先按自定义名称里含“机密”的位置，找不到则用 7 号机库
fn qdoc_hangar_flag(names: &[String]) -> String {
    for (i, n) in names.iter().enumerate() {
        if n.contains("机密") {
            return format!("CorpSAG{}", i + 1);
        }
    }
    "CorpSAG7".to_string()
}

/// 允许直接粘贴完整回调地址，自动截取 code 参数
fn extract_qdoc_code(input: &str) -> String {
    let s = input.trim();
    if s.contains('?') {
        return parse_query(s.split('#').next().unwrap_or("")).remove("code").unwrap_or_default();
    }
    s.to_string()
}

fn qdoc_result(req: Request, ok: bool, msg: &str) {
    let color = if ok { "#34d399" } else { "#fb7185" };
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>腾讯文档授权</title>\
         <body style=\"margin:0;height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#070a11;color:#e6ebf4;font-family:system-ui,'Microsoft YaHei',sans-serif\">\
         <div style=\"text-align:center;max-width:560px;padding:0 24px\">\
         <div style=\"font-size:19px;color:{color};margin-bottom:10px\">腾讯文档授权</div>\
         <div style=\"font-size:13px;color:#8c99b0;line-height:1.8\">{}</div>\
         <div style=\"margin-top:18px\"><a href=\"/\" style=\"color:#38bdf8;text-decoration:none;font-size:13px\">返回资产总览 →</a></div>\
         </div></body>",
        escape_html(msg)
    );
    respond(req, 200, "text/html; charset=utf-8", html)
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
    let session = state.lock().unwrap().session;
    let result = refresh_inner(&state, session);
    let ok = result.is_ok();
    {
        let mut a = state.lock().unwrap();
        a.refreshing = false;
        if a.session != session { return; }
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

// 序列化令牌轮换，避免建制、资产和税务同时使用失效的 refresh_token。
fn active_token(state: &State, session: u64) -> Result<Tokens, String> {
    static ROTATE: Mutex<()> = Mutex::new(());
    let _guard = ROTATE.lock().unwrap();
    let (cfg, tokens) = {
        let a = state.lock().unwrap();
        if a.session != session { return Err("授权已变更".into()); }
        (a.cfg.clone(), a.tokens.clone().ok_or("尚未完成 EVE 授权")?)
    };
    if tokens.expires_at > now() + 60 { return Ok(tokens); }
    if tokens.refresh_token.is_empty() { return Err("请重新授权 EVE".into()); }
    let fresh = esi::refresh_token(&esi::sso_agent(), &cfg.client_id, &cfg.client_secret, &tokens.refresh_token)?;
    let mut a = state.lock().unwrap();
    if a.session != session { return Err("授权已变更".into()); }
    a.tokens = Some(fresh.clone());
    a.store.try_save("tokens.json", &fresh)?;
    Ok(fresh)
}

fn build_doctrine(state: &State) -> Result<serde_json::Value, String> {
    let (snap, mut names, mut cfg_list, agent, dir, flag, label, session) = {
        let a = state.lock().unwrap();
        let snap = a
            .snap
            .clone()
            .ok_or_else(|| "还没有资产数据，请先完成授权并刷新".to_string())?;
        let (flag, label) = doctrine::doctrine_hangar(&a.cfg.hangar_names);
        (
            snap,
            a.names.clone(),
            a.doctrine.configs.clone(),
            a.agent.clone(),
            a.store.dir.clone(),
            flag,
            label,
            a.session,
        )
    };

    let mut ids: HashMap<String, i64> = names
        .iter()
        .map(|(id, n)| (n.to_ascii_lowercase(), *id))
        .collect();

    let original = cfg_list.clone();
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
        .filter(|a| a.location_flag == flag && hull_ids.contains(&a.type_id))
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

    // 舰船自定义名称（ESI assets/names）：本地永久缓存，缺的才请求
    let mut item_names: HashMap<i64, String> = {
        let a = state.lock().unwrap();
        a.store.load("ship_names.json")
    };
    let missing_names: Vec<i64> = ship_ids
        .iter()
        .cloned()
        .filter(|id| !item_names.contains_key(id))
        .collect();
    if !missing_names.is_empty() {
        let tokens = active_token(state, session).ok();
        if let Some(tk) = tokens.as_ref().map(|t| t.access_token.clone()).filter(|t| !t.is_empty()) {
            if snap.corp_id > 0 {
                if let Ok(got) = esi::fetch_asset_names(&agent, snap.corp_id, &tk, &missing_names) {
                    if !got.is_empty() {
                        item_names.extend(got);
                        let a = state.lock().unwrap();
                        a.store.save("ship_names.json", &item_names);
                    }
                }
            }
        }
    }

    let checks = doctrine::DoctrineStore::evaluate(
        &cfg_list, &snap, &flag, &names, &ids, &attrs, &item_names,
    );

    let history = {
        let mut a = state.lock().unwrap();
        if a.session != session || a.doctrine.configs != original
            || a.snap.as_ref().map(|s| s.fetched_at) != Some(snap.fetched_at)
            || doctrine::doctrine_hangar(&a.cfg.hangar_names).0 != flag
        {
            return Err("建制或资产已更新，请重新加载".into());
        }
        a.doctrine.configs = cfg_list.clone();
        a.doctrine.push_history(&snap, &flag, snap.fetched_at);
        a.store.save("doctrine.json", &a.doctrine);
        a.doctrine.history.clone()
    };

    Ok(serde_json::json!({
        "ok": true,
        "hangar": label,
        "configs": cfg_list,
        "results": checks,
        "history": history,
        "attributes_ready": needed.is_empty() || !attrs.is_empty(),
        "fetched_at": snap.fetched_at,
    }))
}

fn refresh_inner(state: &State, session: u64) -> Result<(), String> {
    let (cfg, agent) = {
        let a = state.lock().unwrap();
        (a.cfg.clone(), a.agent.clone())
    };
    let tokens = active_token(state, session)?;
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

    // 估价服务不可用时仍要更新库存，保留旧报价及其真实时间。
    let quote = esi::fetch_prices(&agent, cfg.region_id, &type_ids);

    let ts = now();
    let (prices, prices_at) = match quote {
        Ok(p) if !p.is_empty() || type_ids.is_empty() => (p, ts),
        _ => {
            let a = state.lock().unwrap();
            a.store.log("估价暂不可用，沿用已有报价");
            (a.prices.clone(), a.prices_at)
        }
    };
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
        fetched_at: prices_at,
        region_id: cfg.region_id,
        prices: prices.clone(),
    };

    {
        let mut a = state.lock().unwrap();
        if a.session != session { return Err("授权已变更".into()); }
        a.store.try_save("snapshot.json", &snap)?;
        if a.tax.corp_id != corp_id { a.tax_next = 0; }
        a.snap = Some(snap.clone());
        a.prices = prices;
        a.names = names.clone();
        a.ship_cache = ship_cache;
        a.ship_types = ship_types;
        a.prices_at = prices_at;
        a.next_fetch = ts + (a.cfg.refresh_minutes.max(1) as i64) * 60;
        if prices_at == ts { a.store.save("prices.json", &book); }
        a.store.save("names.json", &names);
        a.store.save("ship_cache.json", &a.ship_cache);
        if a.cfg.qdoc_enabled { a.qdoc_next = 0; }
        let (flag, _) = doctrine::doctrine_hangar(&a.cfg.hangar_names);
        a.doctrine.push_history(&snap, &flag, ts);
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
    let session = state.lock().unwrap().session;
    let result = tax_refresh_inner(&state, full, session);
    let mut a = state.lock().unwrap();
    a.tax_fetching = false;
    if a.session != session { return; }
    a.tax_error = result.as_ref().err().cloned();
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
fn tax_refresh_inner(state: &State, full: bool, session: u64) -> Result<usize, String> {
    let tokens = active_token(state, session)?;
    let (agent, mut archive) = {
        let a = state.lock().unwrap();
        (a.agent.clone(), a.tax.clone())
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
            a.store.try_save(&bak, &old)?;
            a.store.log(&format!("已切换军团，旧纳税归档保存为 {bak}"));
        }
        let archived: TaxArchive = state.lock().unwrap().store.load(&format!("tax_journal_{corp_id}.json"));
        archive = if archived.corp_id == corp_id { archived } else { TaxArchive::default() };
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
                return Err(format!("钱包分部 {division} 同步失败，已保留原归档：{e}"));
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

    let retry_unassigned = full && archive.entries.iter().any(|e| e.payer_id == 0);
    if fresh.is_empty() && !retry_unassigned {
        archive.fetched_at = now();
        let mut a = state.lock().unwrap();
        if a.session != session { return Err("授权已变更".into()); }
        a.store.try_save("tax_journal.json", &archive)?;
        a.tax = archive;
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
    if retry_unassigned {
        for entry in archive.entries.iter().filter(|e| e.payer_id == 0) {
            party.extend([entry.first_party_id, entry.second_party_id].into_iter().filter(|x| *x > 0));
        }
    }
    let ids: Vec<i64> = party.into_iter().collect();
    let detail = esi::resolve_names_detail(&agent, &ids);
    if detail.is_empty() && !ids.is_empty() {
        return Err("实体名称解析失败，稍后重试".into());
    }

    if retry_unassigned {
        for entry in archive.entries.iter_mut().filter(|e| e.payer_id == 0) {
            entry.payer_id = tax::payer_of(entry.first_party_id, entry.second_party_id, &detail);
        }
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
    if a.session != session { return Err("授权已变更".into()); }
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
    a.store.try_save("tax_people.json", &people)?;
    a.store.try_save("tax_journal.json", &archive)?;
    a.tax = archive;
    Ok(added)
}

fn valid_demand(lines: &[fitting::FitLine]) -> bool {
    // 数量还需要能在浏览器的 Number 中精确表示。
    lines.iter().map(|l| i128::from(l.qty)).sum::<i128>() <= 9_007_199_254_740_991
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

#[cfg(test)]
mod review_tests;
