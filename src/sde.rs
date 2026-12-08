use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// SDE 中的一条类型属性
#[derive(Deserialize)]
struct Row {
    #[serde(rename = "typeID")]
    type_id: i64,
    #[serde(rename = "attributeID")]
    attribute_id: i64,
    #[serde(rename = "valueInt")]
    value_int: Option<i64>,
    #[serde(rename = "valueFloat")]
    value_float: Option<f64>,
}

const URL: &str = "https://sde.zzeve.com/dgmTypeAttributes.json";

/// 读取指定类型的全部属性。结果会缓存到本地，原始 SDE 文件只在缺失/过期时下载一次。
pub fn load_attributes(
    dir: &Path,
    agent: &ureq::Agent,
    needed: &HashSet<i64>,
) -> HashMap<i64, HashMap<i64, f64>> {
    if needed.is_empty() {
        return HashMap::new();
    }
    let mut cache: HashMap<i64, HashMap<i64, f64>> =
        fs::read_to_string(dir.join("type_attributes.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

    let missing: HashSet<i64> = needed
        .iter()
        .copied()
        .filter(|id| !cache.contains_key(id))
        .collect();
    if missing.is_empty() {
        return cache;
    }

    let sde = dir.join("sde_dgmTypeAttributes.json");
    let fresh = fs::metadata(&sde)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|d| d < Duration::from_secs(30 * 24 * 3600))
        .unwrap_or(false);
    if !fresh {
        if let Ok(resp) = agent.get(URL).timeout(Duration::from_secs(180)).call() {
            if resp.status() == 200 {
                let mut r = resp.into_reader();
                if let Ok(mut f) = fs::File::create(&sde) {
                    let _ = std::io::copy(&mut r, &mut f);
                }
            }
        }
    }

    let mut got = false;
    if let Ok(text) = fs::read_to_string(&sde) {
        if let Ok(rows) = serde_json::from_str::<Vec<Row>>(&text) {
            for row in rows {
                if !missing.contains(&row.type_id) {
                    continue;
                }
                if let Some(v) = row.value_int.map(|i| i as f64).or(row.value_float) {
                    cache
                        .entry(row.type_id)
                        .or_default()
                        .insert(row.attribute_id, v);
                    got = true;
                }
            }
        }
    }

    if got {
        let keep: HashMap<i64, HashMap<i64, f64>> = needed
            .iter()
            .filter_map(|id| cache.get(id).map(|m| (*id, m.clone())))
            .collect();
        if let Ok(s) = serde_json::to_string(&keep) {
            let _ = fs::write(dir.join("type_attributes.json"), s);
        }
    }
    cache
}

/// 判断两类装备的属性是否完全一致（用于「名字不同但属性相同」的等效判断）
pub fn attrs_equal(a: &HashMap<i64, f64>, b: &HashMap<i64, f64>) -> bool {
    if a.is_empty() || b.is_empty() || a.len() != b.len() {
        return false;
    }
    a.iter().all(|(k, v)| {
        b.get(k)
            .map(|w| (v - w).abs() < 1e-6)
            .unwrap_or(false)
    })
}
