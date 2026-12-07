use crate::store::{AssetItem, Snapshot};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// 配置文本里的一行：物品名 + 数量
#[derive(Clone, Debug)]
pub struct FitLine {
    pub name: String,
    pub qty: i64,
}

/// 解析装配配置文本，支持 `Name x10` / `Name X 10` / `Name ×10`，不带数量默认为 1
pub fn parse_fit(text: &str) -> Vec<FitLine> {
    let mut out: Vec<FitLine> = Vec::new();
    for raw in text.lines() {
        let line = raw
            .trim()
            .trim_start_matches(|c: char| matches!(c, '*' | '-' | '·'))
            .trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        let (name, qty) = split_qty(line);
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(f) = out
            .iter_mut()
            .find(|f| f.name.eq_ignore_ascii_case(name))
        {
            f.qty += qty;
        } else {
            out.push(FitLine {
                name: name.to_string(),
                qty,
            });
        }
    }
    out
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
