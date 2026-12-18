use crate::store::{AssetItem, Price, Snapshot};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone)]
pub struct Node {
    pub key: String,
    pub name: String,
    pub kind: &'static str,
    pub type_id: i64,
    pub qty: i64,
    pub price: f64,
    pub value: f64,
    pub child_count: usize,
    pub children: Vec<Node>,
}

#[derive(Serialize)]
pub struct TreeOut {
    pub total: f64,
    pub isk: f64,
    pub asset_value: f64,
    pub hangar_count: usize,
    pub item_count: usize,
    pub ship_count: i64,
    pub priced_count: usize,
    pub missing: Vec<String>,
    pub ships: Vec<ShipStat>,
    pub nodes: Vec<Node>,
}

#[derive(Serialize, Clone)]
pub struct ShipStat {
    pub type_id: i64,
    pub name: String,
    pub count: i64,
    pub value: f64,
}

struct Ctx<'a> {
    assets: &'a [AssetItem],
    children: HashMap<i64, Vec<usize>>,
    prices: &'a HashMap<i64, Price>,
    names: &'a HashMap<i64, String>,
    ship_types: &'a HashSet<i64>,
    missing: HashSet<i64>,
}

impl<'a> Ctx<'a> {
    fn type_name(&self, type_id: i64) -> String {
        self.names
            .get(&type_id)
            .cloned()
            .unwrap_or_else(|| format!("未知物品 #{type_id}"))
    }

    fn build_item(&mut self, idx: usize, depth: usize, seen: &mut HashSet<i64>) -> Node {
        let a = &self.assets[idx];
        let price = self.prices.get(&a.type_id).map(|p| p.value()).unwrap_or(0.0);
        if price <= 0.0 && a.type_id > 0 {
            self.missing.insert(a.type_id);
        }
        let qty = a.quantity.max(1);
        let mut value = price * qty as f64;
        let mut kids: Vec<Node> = Vec::new();

        if depth < 40 && seen.insert(a.item_id) {
            if let Some(list) = self.children.get(&a.item_id).cloned() {
                for ci in list {
                    let child = self.build_item(ci, depth + 1, seen);
                    value += child.value;
                    kids.push(child);
                }
            }
        }
        kids.sort_by(|x, y| y.value.partial_cmp(&x.value).unwrap_or(std::cmp::Ordering::Equal));

        let kind = if self.ship_types.contains(&a.type_id) {
            "ship"
        } else if !kids.is_empty() {
            "container"
        } else {
            "item"
        };

        Node {
            key: format!("i{}", a.item_id),
            name: self.type_name(a.type_id),
            kind,
            type_id: a.type_id,
            qty,
            price,
            value,
            child_count: kids.len(),
            children: kids,
        }
    }
}

/// 机库排序权重：CorpSAG1-7 → 1-7，其余分区排在后
fn hangar_rank(flag: &str) -> i64 {
    if let Some(rest) = flag.strip_prefix("CorpSAG") {
        if let Ok(n) = rest.parse::<i64>() {
            if (1..=7).contains(&n) {
                return n;
            }
        }
    }
    100
}

/// 军团资产里的分区标记 → 机库名称（1-7 号机库名称可由用户按军团配置）
fn hangar_name(flag: &str, custom: &[String]) -> String {
    if let Some(rest) = flag.strip_prefix("CorpSAG") {
        if let Ok(n) = rest.parse::<usize>() {
            if (1..=7).contains(&n) {
                if let Some(name) = custom
                    .get(n - 1)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                {
                    return name.to_string();
                }
                return format!("机库 {n}");
            }
        }
    }
    match flag {
        "CorpDeliveries" => "投递".into(),
        "CorpMarket" => "市场".into(),
        "FleetHangar" => "舰队机库".into(),
        "ShipHangar" => "舰船机库".into(),
        "OfficeFolder" => "办公室".into(),
        "Unlocked" => "未锁定".into(),
        "Locked" => "已锁定".into(),
        "Cargo" => "货舱".into(),
        "" => "其他".into(),
        other => other.to_string(),
    }
}

pub fn build(
    snap: &Snapshot,
    prices: &HashMap<i64, Price>,
    names: &HashMap<i64, String>,
    ship_types: &HashSet<i64>,
    hangar_names: &[String],
) -> TreeOut {
    let item_ids: HashSet<i64> = snap.assets.iter().map(|a| a.item_id).collect();

    // 办公室（Office）只是位于建筑里的文件夹壳，其内容直接挂到所在建筑
    let mut office_parent: HashMap<i64, i64> = HashMap::new();
    for a in &snap.assets {
        if a.location_flag == "OfficeFolder"
            && !item_ids.contains(&a.location_id)
        {
            office_parent.insert(a.item_id, a.location_id);
        }
    }

    let mut children: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, a) in snap.assets.iter().enumerate() {
        // 办公室自身不展示，内容已在下面归到建筑
        if office_parent.contains_key(&a.item_id) {
            continue;
        }
        let loc = if a.location_type == "item" && item_ids.contains(&a.location_id) {
            *office_parent.get(&a.location_id).unwrap_or(&a.location_id)
        } else {
            a.location_id
        };
        children.entry(loc).or_default().push(i);
    }

    let mut ctx = Ctx {
        assets: &snap.assets,
        children,
        prices,
        names,
        ship_types,
        missing: HashSet::new(),
    };

    // 顶层位置：location_id 不属于任何资产（空间站 / 建筑 / 星系）
    let mut roots: HashMap<i64, Vec<usize>> = HashMap::new();
    for (loc_id, idxs) in &ctx.children {
        if !item_ids.contains(loc_id) {
            roots.insert(*loc_id, idxs.clone());
        }
    }

    let mut nodes: Vec<Node> = Vec::new();
    let mut asset_value = 0.0;

    let root_ids: Vec<i64> = roots.keys().cloned().collect();
    for loc_id in root_ids {
        let idxs = roots.get(&loc_id).cloned().unwrap_or_default();

        // 位置下面先按机库分区（location_flag）分组：空间站/建筑 → 机库 → 船/物品
        let mut by_flag: HashMap<String, Vec<usize>> = HashMap::new();
        for idx in idxs {
            by_flag
                .entry(snap.assets[idx].location_flag.clone())
                .or_default()
                .push(idx);
        }
        let mut hangars: Vec<(i64, Node)> = Vec::new();
        for (flag, group) in by_flag {
            let mut seen: HashSet<i64> = HashSet::new();
            let mut kids: Vec<Node> = Vec::new();
            for idx in group {
                let n = ctx.build_item(idx, 0, &mut seen);
                asset_value += n.value;
                kids.push(n);
            }
            kids.sort_by(|x, y| y.value.partial_cmp(&x.value).unwrap_or(std::cmp::Ordering::Equal));
            let value: f64 = kids.iter().map(|k| k.value).sum();
            let direct_qty: i64 = kids.iter().map(|k| k.qty).sum();
            hangars.push((
                hangar_rank(&flag),
                Node {
                    key: format!("h{loc_id}:{flag}"),
                    name: hangar_name(&flag, hangar_names),
                    kind: "hangar",
                    type_id: 0,
                    qty: direct_qty,
                    price: 0.0,
                    value,
                    child_count: kids.len(),
                    children: kids,
                },
            ));
        }
        // 机库 1-7 固定按序号排列；投递/市场等排在其后，内部按价值倒序
        hangars.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.value.partial_cmp(&a.1.value).unwrap_or(std::cmp::Ordering::Equal))
        });
        let hangars: Vec<Node> = hangars.into_iter().map(|(_, n)| n).collect();
        let value: f64 = hangars.iter().map(|h| h.value).sum();

        let name = ctx
            .names
            .get(&loc_id)
            .cloned()
            .unwrap_or_else(|| format!("未知位置 #{loc_id}"));

        nodes.push(Node {
            key: format!("l{loc_id}"),
            name,
            kind: "location",
            type_id: 0,
            qty: 0,
            price: 0.0,
            value,
            child_count: hangars.len(),
            children: hangars,
        });
    }
    nodes.sort_by(|x, y| y.value.partial_cmp(&x.value).unwrap_or(std::cmp::Ordering::Equal));

    let isk: f64 = snap.wallets.iter().map(|w| w.balance).sum();
    let item_count = snap.assets.len() - office_parent.len();
    let priced_count = snap
        .assets
        .iter()
        .filter(|a| !office_parent.contains_key(&a.item_id))
        .filter(|a| prices.get(&a.type_id).map(|p| p.value()).unwrap_or(0.0) > 0.0)
        .count();

    let mut missing: Vec<String> = ctx
        .missing
        .iter()
        .take(40)
        .map(|id| ctx.type_name(*id))
        .collect();
    missing.sort();

    // 舰船统计：按类型分类判断（is_singleton 会把无人机/蓝图等误判为船）
    let mut ship_map: HashMap<i64, (i64, f64)> = HashMap::new();
    for a in &snap.assets {
        if !ship_types.contains(&a.type_id) {
            continue;
        }
        let qty = a.quantity.max(1);
        let price = prices.get(&a.type_id).map(|p| p.value()).unwrap_or(0.0);
        let e = ship_map.entry(a.type_id).or_insert((0, 0.0));
        e.0 += qty;
        e.1 += price * qty as f64;
    }
    let mut ships: Vec<ShipStat> = ship_map
        .into_iter()
        .map(|(type_id, (count, value))| ShipStat {
            type_id,
            name: ctx.type_name(type_id),
            count,
            value,
        })
        .collect();
    ships.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then(b.value.partial_cmp(&a.value).unwrap_or(std::cmp::Ordering::Equal))
    });
    let ship_count: i64 = ships.iter().map(|s| s.count).sum();

    TreeOut {
        total: isk + asset_value,
        isk,
        asset_value,
        hangar_count: nodes.len(),
        item_count,
        ship_count,
        priced_count,
        missing,
        ships,
        nodes,
    }
}

/// 统计某个机库分区（如 CorpSAG7 = 机密）下全部物品的数量：递归展开容器，只统计最底层物品，
/// 同名物品按 type_id 汇总，结果按英文名升序排列，供腾讯文档同步使用。
pub fn hangar_item_totals(
    snap: &Snapshot,
    names: &HashMap<i64, String>,
    flag: &str,
) -> Vec<(String, i64)> {
    let mut children: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, a) in snap.assets.iter().enumerate() {
        if a.location_type == "item" {
            children.entry(a.location_id).or_default().push(i);
        }
    }

    let mut totals: HashMap<i64, i64> = HashMap::new();
    let mut stack: Vec<usize> = snap
        .assets
        .iter()
        .enumerate()
        .filter(|(_, a)| a.location_flag == flag)
        .map(|(i, _)| i)
        .collect();

    let mut visited = HashSet::new();
    while let Some(idx) = stack.pop() {
        let a = &snap.assets[idx];
        if !visited.insert(a.item_id) {
            continue;
        }
        match children.get(&a.item_id) {
            Some(list) if !list.is_empty() => {
                for k in list {
                    stack.push(*k);
                }
            }
            _ => {
                *totals.entry(a.type_id).or_insert(0) += a.quantity.max(1);
            }
        }
    }

    let mut rows: Vec<(String, i64)> = totals
        .into_iter()
        .map(|(type_id, qty)| {
            (
                names
                    .get(&type_id)
                    .cloned()
                    .unwrap_or_else(|| format!("Unknown #{type_id}")),
                qty,
            )
        })
        .collect();
    rows.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    rows
}
