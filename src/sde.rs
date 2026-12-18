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
    // 仅在整份数据解析通过后替换旧文件。并发建制检查共用一份已验证的数据。
    use std::sync::Mutex;
    static ROWS: Mutex<Option<(std::path::PathBuf, SystemTime, Vec<Row>)>> = Mutex::new(None);
    let mut cache = ROWS.lock().unwrap();
    let sde = dir.join("sde_dgmTypeAttributes.json");
    let fresh = |time: SystemTime| time.elapsed().unwrap_or_default() < Duration::from_secs(30 * 86400);
    if !matches!(cache.as_ref(), Some((path, t, _)) if path == &sde && fresh(*t)) {
        let modified = fs::metadata(&sde).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        let mut rows = fs::read(&sde).ok().and_then(|bytes| parse_rows(&bytes));
        let mut stamp = modified;
        if rows.is_none() || !fresh(modified) {
            let mut bytes = Vec::new();
            if let Ok(resp) = agent.get(URL).timeout(Duration::from_secs(180)).call() {
                if resp.status() == 200 && std::io::copy(&mut resp.into_reader(), &mut bytes).is_ok() {
                    if let Some(new_rows) = parse_rows(&bytes) {
                        let tmp = sde.with_extension("tmp");
                        if fs::write(&tmp, &bytes).is_ok() {
                            let _ = fs::rename(tmp, &sde);
                        }
                        rows = Some(new_rows);
                        stamp = SystemTime::now();
                    }
                }
            }
        }
        let Some(rows) = rows else { return HashMap::new() };
        *cache = Some((sde, stamp, rows));
    }
    let mut result: HashMap<i64, HashMap<i64, f64>> = HashMap::new();
    for row in &cache.as_ref().unwrap().2 {
        if needed.contains(&row.type_id) {
            if let Some(v) = row.value_int.map(|i| i as f64).or(row.value_float) {
                result.entry(row.type_id).or_default().insert(row.attribute_id, v);
            }
        }
    }
    result
}

fn parse_rows(bytes: &[u8]) -> Option<Vec<Row>> {
    serde_json::from_slice::<Vec<Row>>(bytes).ok().filter(|rows| !rows.is_empty())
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

#[test]
fn reject_partial_download() {
    assert!(parse_rows(br#"[{"typeID":2,"attributeID":1,"valueFloat":0.963"#).is_none());
    assert!(parse_rows(br#"[{"typeID":2,"attributeID":1,"valueFloat":0.963}]"#).is_some());
}
