use crate::fitting::{self, FitLine};
use crate::sde::attrs_equal;
use crate::store::Snapshot;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

fn one() -> i64 {
    1
}

/// 一条建制配置
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct FitConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ship_name: String,
    #[serde(default)]
    pub type_id: i64,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct HistoryPoint {
    pub at: i64,
    #[serde(default)]
    pub counts: BTreeMap<String, i64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct DoctrineStore {
    #[serde(default)]
    pub configs: Vec<FitConfig>,
    #[serde(default)]
    pub history: Vec<HistoryPoint>,
}

#[derive(Serialize, Clone)]
pub struct Diff {
    /// missing / extra / equivalent
    pub kind: String,
    pub name: String,
    pub qty: i64,
    pub note: String,
}

#[derive(Serialize)]
pub struct ShipCheck {
    pub item_id: i64,
    /// 舰船自定义名称（ESI assets/names），拿不到时为空
    pub name: String,
    /// 只缺电容电池或只多了保蛋船时不算差异，仅提示
    pub ok: bool,
    /// 缺少电容电池（Cap Booster）
    pub cap_booster: bool,
    /// 舰船机库（FrigateEscapeBay）中存在差异
    pub escape_bay: bool,
    pub diffs: Vec<Diff>,
}

#[derive(Serialize)]
pub struct FitCheck {
    pub id: String,
    pub name: String,
    pub ship_name: String,
    pub type_id: i64,
    pub count: i64,
    pub in_hangar: i64,
    pub missing_ships: i64,
    pub ships: Vec<ShipCheck>,
}

/// 建制机库：优先取名称里含「建制」的分区，否则回退到 4 号机库
pub fn doctrine_hangar(names: &[String]) -> (String, String) {
    for (i, n) in names.iter().enumerate().take(7) {
        if n.contains("建制") {
            return (format!("CorpSAG{}", i + 1), n.clone());
        }
    }
    let label = names.get(3).cloned().unwrap_or_else(|| "建制".into());
    ("CorpSAG4".to_string(), label)
}

/// 旗舰机库：优先取名称里含「旗舰」的分区，否则回退到 6 号机库
pub fn capital_hangar(names: &[String]) -> (String, String) {
    for (i, n) in names.iter().enumerate().take(7) {
        if n.contains("旗舰") {
            return (format!("CorpSAG{}", i + 1), n.clone());
        }
    }
    let label = names.get(5).cloned().unwrap_or_else(|| "旗舰".into());
    ("CorpSAG6".to_string(), label)
}

/// 建制检查同时覆盖建制机库与旗舰机库
pub fn doctrine_hangars(names: &[String]) -> (Vec<String>, String) {
    let (f1, l1) = doctrine_hangar(names);
    let (f2, l2) = capital_hangar(names);
    if f1 == f2 {
        (vec![f1], l1)
    } else {
        (vec![f1, f2], format!("{l1} + {l2}"))
    }
}

/// 取出配置里的装备行：首行若是 `[船体, 名称]` 则忽略
pub fn parse_body(text: &str) -> Vec<FitLine> {
    let mut body = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.contains(']') && body.trim().is_empty() {
            continue;
        }
        body.push_str(raw);
        body.push('\n');
    }
    fitting::parse_fit(&body)
}

/// 从 `[船体, 名称]` 里提取船体名
pub fn hull_from_text(text: &str) -> Option<String> {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if let Some(end) = line.find(']') {
                let name = line[1..end].split(',').next().unwrap_or("").trim();
                if !name.is_empty() {
                    return Some(name.to_string());
                }
            }
        }
        break;
    }
    None
}

impl DoctrineStore {
    /// 记录一次刷新时各建制船体在机库（建制 + 旗舰）中的数量
    pub fn push_history(&mut self, snap: &Snapshot, flags: &[String], at: i64) {
        let mut tracked: Vec<i64> = self
            .configs
            .iter()
            .map(|c| c.type_id)
            .filter(|id| *id > 0)
            .collect();
        tracked.sort_unstable();
        tracked.dedup();
        if tracked.is_empty() {
            return;
        }
        let mut counts = BTreeMap::new();
        for id in tracked {
            let n = snap
                .assets
                .iter()
                .filter(|a| flags.iter().any(|f| a.location_flag == *f) && a.type_id == id)
                .count() as i64;
            counts.insert(id.to_string(), n);
        }
        if let Some(last) = self.history.last_mut() {
            if last.at == at {
                last.counts = counts;
                return;
            }
        }
        self.history.push(HistoryPoint { at, counts });
        if self.history.len() > 500 {
            let drop = self.history.len() - 500;
            self.history.drain(0..drop);
        }
    }

    /// 用当前机库快照核对每条建制配置
    pub fn evaluate(
        configs: &[FitConfig],
        snap: &Snapshot,
        flags: &[String],
        names: &HashMap<i64, String>,
        ids: &HashMap<String, i64>,
        attrs: &HashMap<i64, HashMap<i64, f64>>,
        item_names: &HashMap<i64, String>,
    ) -> Vec<FitCheck> {
        // 建立父子关系，便于取船上的装备
        let mut children: HashMap<i64, Vec<&crate::store::AssetItem>> = HashMap::new();
        for a in &snap.assets {
            if a.location_type == "item" {
                children.entry(a.location_id).or_default().push(a);
            }
        }

        let mut out = Vec::new();
        for cfg in configs {
            let hull_name = |id: i64| {
                names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("type:{id}"))
            };

            // 期望装备（按 type_id 汇总）
            let mut expected: HashMap<i64, i64> = HashMap::new();
            let mut diffs_pre: Vec<Diff> = Vec::new();
            for line in parse_body(&cfg.text) {
                match ids.get(&line.name.to_ascii_lowercase()) {
                    Some(&tid) => {
                        *expected.entry(tid).or_insert(0) += line.qty;
                    }
                    None => diffs_pre.push(Diff {
                        kind: "missing".into(),
                        name: line.name.clone(),
                        qty: line.qty,
                        note: "配置中的名称无法识别".into(),
                    }),
                }
            }

            let ships: Vec<&crate::store::AssetItem> = snap
                .assets
                .iter()
                .filter(|a| flags.iter().any(|f| a.location_flag == *f) && a.type_id == cfg.type_id)
                .collect();

            let mut ship_checks = Vec::new();
            for ship in &ships {
                let mut actual: HashMap<i64, i64> = HashMap::new();
                let mut slots: HashMap<i64, Vec<String>> = HashMap::new();
                if let Some(kids) = children.get(&ship.item_id) {
                    for k in kids {
                        *actual.entry(k.type_id).or_insert(0) += k.quantity.max(1);
                        slots
                            .entry(k.type_id)
                            .or_default()
                            .push(k.location_flag.clone());
                    }
                }

                let mut exp_left = expected.clone();
                let mut act_left = actual.clone();
                for (tid, q) in exp_left.iter_mut() {
                    if let Some(a) = act_left.get_mut(tid) {
                        let m = (*q).min(*a);
                        *q -= m;
                        *a -= m;
                    }
                }

                let mut diffs: Vec<Diff> = diffs_pre.clone();

                // 名称不同但属性完全一致的装备视为等效
                let mut exp_vec: Vec<(i64, i64)> = exp_left
                    .iter()
                    .filter(|(_, q)| **q > 0)
                    .map(|(t, q)| (*t, *q))
                    .collect();
                exp_vec.sort_by_key(|x| x.1);
                for (et, eq) in exp_vec.iter_mut() {
                    if *eq <= 0 {
                        continue;
                    }
                    let Some(ea) = attrs.get(et) else { continue };
                    let mut found: Option<i64> = None;
                    for (at, aq) in act_left.iter() {
                        if *aq > 0 {
                            if let Some(aa) = attrs.get(at) {
                                if attrs_equal(ea, aa) {
                                    found = Some(*at);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(at) = found {
                        let aq = act_left.get_mut(&at).unwrap();
                        let m = (*eq).min(*aq);
                        *eq -= m;
                        *aq -= m;
                        diffs.push(Diff {
                            kind: "equivalent".into(),
                            name: format!("{} → {}", hull_name(*et), hull_name(at)),
                            qty: m,
                            note: "属性完全一致，视为等效".into(),
                        });
                    }
                }

                for (tid, q) in &exp_vec {
                    if *q > 0 {
                        diffs.push(Diff {
                            kind: "missing".into(),
                            name: hull_name(*tid),
                            qty: *q,
                            note: "缺少".into(),
                        });
                    }
                }
                for (tid, q) in act_left {
                    if q > 0 {
                        let mut sl = slots.get(&tid).cloned().unwrap_or_default();
                        sl.sort();
                        sl.dedup();
                        diffs.push(Diff {
                            kind: "extra".into(),
                            name: hull_name(tid),
                            qty: q,
                            note: if sl.is_empty() {
                                "多余".into()
                            } else {
                                format!("多余（{}）", sl.join(", "))
                            },
                        });
                    }
                }

                // 只缺电容电池、或只多了保蛋船，都不算差异，仅作黄色提示
                let tolerated = |d: &Diff| {
                    (d.kind == "missing" && d.name.to_ascii_lowercase().contains("cap booster"))
                        || (d.kind == "extra" && d.note.contains("FrigateEscapeBay"))
                };
                let cap_booster = diffs
                    .iter()
                    .any(|d| d.kind == "missing" && d.name.to_ascii_lowercase().contains("cap booster"));
                let escape_bay = diffs
                    .iter()
                    .any(|d| d.kind == "extra" && d.note.contains("FrigateEscapeBay"));
                let ok = diffs.iter().all(tolerated);

                ship_checks.push(ShipCheck {
                    item_id: ship.item_id,
                    name: item_names.get(&ship.item_id).cloned().unwrap_or_default(),
                    ok,
                    cap_booster,
                    escape_bay,
                    diffs,
                });
            }

            ship_checks.sort_by_key(|s| s.item_id);
            let in_hangar = ship_checks.len() as i64;
            out.push(FitCheck {
                id: cfg.id.clone(),
                name: if cfg.name.is_empty() {
                    cfg.ship_name.clone()
                } else {
                    cfg.name.clone()
                },
                ship_name: cfg.ship_name.clone(),
                type_id: cfg.type_id,
                count: cfg.count.max(1),
                in_hangar,
                missing_ships: (cfg.count.max(1) - in_hangar).max(0),
                ships: ship_checks,
            });
        }
        out
    }
}
