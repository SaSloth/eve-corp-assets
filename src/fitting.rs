use crate::store::{AssetItem, Snapshot};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// 配置文本里的一行：物品名 + 数量
#[derive(Clone, Debug)]
pub struct FitLine {
    pub name: String,
    pub qty: i64,
}

/// 解析 EFT。装备和装填物各自支持 x10、X 10 或 ×10，省略数量时各计 1 件。
pub fn parse_fit(text: &str) -> Vec<FitLine> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw
            .trim()
            .trim_start_matches(|c: char| matches!(c, '*' | '-' | '·'))
            .trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        // 先跳过 EFT 标题和空槽，避免把 [船体, 配置名] 当成装备与弹药。
        if let Some(tag) = line.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            if tag.contains([',', '，']) || (tag.starts_with("Empty ") && tag.ends_with(" slot")) {
                continue;
            }
        }

        // 仅拆完整的“装备, 装填物”对。格式异常的行原样交给名称解析，避免静默漏项。
        match line.split_once([',', '，']) {
            Some((module, charge))
                if !module.trim().is_empty()
                    && !charge.trim().is_empty()
                    && !charge.contains([',', '，']) =>
            {
                add_item(&mut out, module);
                add_item(&mut out, charge);
            }
            _ => add_item(&mut out, line),
        }
    }
    out
}

fn add_item(out: &mut Vec<FitLine>, part: &str) {
    let (name, qty) = split_qty(part.trim());
    let name = name.trim();
    if let Some(item) = out.iter_mut().find(|f| f.name.eq_ignore_ascii_case(name)) {
        item.qty = item.qty.saturating_add(qty);
    } else {
        out.push(FitLine {
            name: name.to_string(),
            qty,
        });
    }
}

fn split_qty(line: &str) -> (String, i64) {
    let chars: Vec<char> = line.chars().collect();
    let mut end = chars.len();
    while end > 0 && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && chars[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start < end {
        let digits: String = chars[start..end].iter().collect();
        if let Ok(qty) = digits.parse::<i64>() {
            // 数字前面必须是 x / ×（允许中间有空格），否则视为名称的一部分
            let mut p = start;
            while p > 0 && chars[p - 1].is_whitespace() {
                p -= 1;
            }
            if p > 0 && matches!(chars[p - 1], 'x' | 'X' | '×') {
                let name: String = chars[..p - 1].iter().collect();
                if !name.trim().is_empty() && qty > 0 {
                    return (name, qty);
                }
            }
        }
    }
    (line.to_string(), 1)
}

/// 把一份配置按条数并入总需求（同名物品累加），用于多个配置共用库存
pub fn merge(merged: &mut Vec<FitLine>, lines: &[FitLine], ships: i64) {
    for line in lines {
        let qty = line.qty * ships;
        if let Some(m) = merged.iter_mut().find(|m| m.name.eq_ignore_ascii_case(&line.name)) {
            m.qty += qty;
        } else {
            merged.push(FitLine {
                name: line.name.clone(),
                qty,
            });
        }
    }
}

/// 机密机库：优先取名称里含「机密」的分区，否则回退到 7 号机库
pub fn confidential_hangar(names: &[String]) -> (String, String) {
    for (i, n) in names.iter().enumerate().take(7) {
        if n.contains("机密") {
            return (format!("CorpSAG{}", i + 1), n.clone());
        }
    }
    let label = names.get(6).cloned().unwrap_or_else(|| "机密".into());
    ("CorpSAG7".to_string(), label)
}

/// 机密机库可用库存（按 type_id 汇总）。
/// 只统计机库直放物品与容器内的物品；机库里的舰船及其装配/货舱物品全部排除。
pub fn confidential_stock(
    snap: &Snapshot,
    ship_types: &HashSet<i64>,
    flag: &str,
) -> HashMap<i64, i64> {
    let mut children: HashMap<i64, Vec<&AssetItem>> = HashMap::new();
    for a in &snap.assets {
        if a.location_type == "item" {
            children.entry(a.location_id).or_default().push(a);
        }
    }

    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut stack: Vec<&AssetItem> = snap
        .assets
        .iter()
        .filter(|a| a.location_flag == flag)
        .collect();
    while let Some(a) = stack.pop() {
        // 船（以及船上装着的装备、货柜）不算库存
        if ship_types.contains(&a.type_id) {
            continue;
        }
        *counts.entry(a.type_id).or_insert(0) += a.quantity.max(1);
        if let Some(kids) = children.get(&a.item_id) {
            stack.extend(kids.iter().copied());
        }
    }
    counts
}

#[derive(Serialize)]
pub struct NeedLine {
    pub name: String,
    pub type_id: i64,
    pub need: i64,
    pub have: i64,
    pub buy: i64,
    pub price: f64,
    pub total: f64,
}

/// 按机库库存计算缺口，`prices` 提供 Jita 最低卖单价
pub fn shortage(
    parsed: &[FitLine],
    ships: i64,
    ids: &HashMap<String, i64>,
    stock: &HashMap<i64, i64>,
    prices: &HashMap<i64, f64>,
    names: &HashMap<i64, String>,
) -> (Vec<NeedLine>, Vec<String>) {
    let mut items: Vec<NeedLine> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for line in parsed {
        let Some(&type_id) = ids.get(&line.name.to_ascii_lowercase()) else {
            missing.push(line.name.clone());
            continue;
        };
        let need = line.qty * ships;
        let have = stock.get(&type_id).copied().unwrap_or(0).min(need);
        let buy = (need - have).max(0);
        let price = prices.get(&type_id).copied().unwrap_or(0.0);
        items.push(NeedLine {
            name: names
                .get(&type_id)
                .cloned()
                .unwrap_or_else(|| line.name.clone()),
            type_id,
            need,
            have,
            buy,
            price,
            total: price * buy as f64,
        });
    }
    items.sort_by(|a, b| {
        (b.buy > 0)
            .cmp(&(a.buy > 0))
            .then(b.total.partial_cmp(&a.total).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.name.cmp(&b.name))
    });
    (items, missing)
}

#[cfg(test)]
mod loaded_charge_tests {
    use super::*;

    const PAIR: &str = "Mega Modulated Pulse Energy Beam I, Imperial Navy Multifrequency L";

    #[test]
    fn loaded_crystals_and_cargo_share_stock_across_ships() {
        let fit = format!(
            "[Apocalypse, Pulse]\r\n{PAIR}\r\n{PAIR}\r\n[Empty Med slot]\r\n\r\nImperial Navy Multifrequency L x6"
        );
        let mut demand = Vec::new();
        merge(&mut demand, &parse_fit(&fit), 3);
        merge(&mut demand, &parse_fit("imperial navy multifrequency l ×2"), 1);
        let ids = HashMap::from([
            ("mega modulated pulse energy beam i".into(), 7087),
            ("imperial navy multifrequency l".into(), 23105),
        ]);
        let stock = HashMap::from([(7087, 1), (23105, 12)]);
        let (items, missing) = shortage(&demand, 1, &ids, &stock, &HashMap::new(), &HashMap::new());
        assert!(missing.is_empty());
        assert_eq!(items.len(), 2);
        let counts = |id| {
            let item = items.iter().find(|i| i.type_id == id).unwrap();
            (item.need, item.have, item.buy)
        };
        assert_eq!(counts(7087), (6, 1, 5));
        assert_eq!(counts(23105), (26, 12, 14));
    }

    #[test]
    fn quantities_on_each_side_and_unknown_charges_are_independent() {
        let lines = parse_fit("Launcher x2， Charge X 40\nLauncher,Unknown");
        let ids = HashMap::from([("launcher".into(), 1), ("charge".into(), 2)]);
        let empty = HashMap::new();
        let (items, missing) = shortage(&lines, 1, &ids, &empty, &HashMap::new(), &HashMap::new());
        assert_eq!(missing, ["Unknown"]);
        assert_eq!(items.iter().find(|i| i.type_id == 1).unwrap().need, 3);
        assert_eq!(items.iter().find(|i| i.type_id == 2).unwrap().need, 40);
    }

    #[test]
    fn doctrine_and_fitting_use_the_same_loaded_charge_rules() {
        let fit = format!("[Apocalypse, Pulse]\n{PAIR}\n# note, ignored\n// comment, ignored");
        let lines = crate::doctrine::parse_body(&fit);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].name, "Mega Modulated Pulse Energy Beam I");
        assert_eq!(lines[1].name, "Imperial Navy Multifrequency L");
        assert!(lines.iter().all(|item| item.qty == 1));
    }

    #[test]
    fn malformed_pairs_remain_visible_for_review() {
        for line in ["Gun,", ", Crystal", "Gun, Crystal, Extra"] {
            let lines = parse_fit(line);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].name, line);
        }
    }
}
