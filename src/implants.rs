use crate::{
    esi,
    store::{now, PriceBook},
    State,
};
use serde_json::{json, Value};
use std::sync::Mutex;

pub const CATALOG: &str = include_str!("../data/implants.json");
// Don't block asset work or race other tabs during a quote refresh.
static FETCH: Mutex<()> = Mutex::new(());
pub fn quotes(state: &State, refresh: bool) -> Value {
    let _guard = FETCH.lock().unwrap_or_else(|e| e.into_inner());
    let (region, agent, mut book) = {
        let a = state.lock().unwrap();
        (
            a.cfg.region_id,
            a.agent.clone(),
            a.store.load::<PriceBook>("implant_prices.json"),
        )
    };
    if book.region_id != region {
        book = PriceBook {
            region_id: region,
            ..Default::default()
        };
    }
    let mut warning = String::new();
    let age = now() - book.fetched_at;
    if age < 0 || age >= 900 || (refresh && age >= 15) {
        let catalog: Value = serde_json::from_str(CATALOG).expect("invalid embedded catalog");
        let ids: Vec<_> = catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x["id"].as_i64())
            .collect();
        match esi::fetch_prices(&agent, region, &ids) {
            Ok(prices) if prices.values().any(|p| p.sell_min > 0.0) => {
                book = PriceBook {
                    region_id: region,
                    fetched_at: now(),
                    prices,
                };
                if let Err(e) = state
                    .lock()
                    .unwrap()
                    .store
                    .try_save("implant_prices.json", &book)
                {
                    warning = format!("价格缓存写入失败 {e}");
                }
            }
            Ok(_) => warning = "市场没有返回有效卖单".into(),
            Err(e) => warning = format!("市场刷新失败 {e}"),
        }
    }
    json!({"book":book,"warning":warning})
}
