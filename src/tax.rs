use crate::store::{KnownChar, Person, TaxArchive, TaxPeople};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// 纳入报表的税种：ref_type → 中文名。只统计赏金税与任务税。
///
/// 注意：军团钱包里成员缴纳的"军团税"绝大多数记在 `bounty_prizes` 上
/// （赏金结算时按税率抽成转入军团钱包，first_party 为 CONCORD，
/// second_party 为缴税角色），而不是 `corporation_tax`。
pub fn classify(ref_type: &str) -> Option<&'static str> {
    Some(match ref_type {
        "bounty_prizes" => "赏金税",
        "corporation_tax" => "任务税",
        _ => return None,
    })
}

/// 从一笔流水的两个参与方里找出缴纳人角色
pub fn payer_of(
    first: i64,
    second: i64,
    detail: &HashMap<i64, (String, String)>,
) -> i64 {
    let mut chars: Vec<i64> = Vec::new();
    for id in [first, second] {
        if id > 0 && detail.get(&id).map(|x| x.1.as_str()) == Some("character") {
            chars.push(id);
        }
    }
    if chars.len() == 1 {
        chars[0]
    } else {
        0
    }
}

#[derive(Serialize, Default, Clone)]
pub struct MonthCell {
    pub tax: f64,
    pub count: i64,
    /// 税种中文名 → 金额
    pub types: BTreeMap<String, f64>,
}

#[derive(Serialize, Clone)]
pub struct CharRef {
    pub id: i64,
    pub name: String,
    pub total: f64,
    pub months: BTreeMap<String, f64>,
}

#[derive(Serialize, Clone)]
pub struct PersonRow {
    /// 报表内部唯一键：合并成员为配置 id，未合并角色为 c{角色ID}，未归属为 public
    pub key: String,
    pub name: String,
    pub merged: bool,
    pub characters: Vec<CharRef>,
    pub months: BTreeMap<String, MonthCell>,
    pub total: f64,
    pub count: i64,
}

#[derive(Serialize)]
pub struct TypeStat {
    pub ref_type: String,
    pub label: String,
    pub total: f64,
    pub count: i64,
}

#[derive(Serialize)]
pub struct TaxReport {
    pub months: Vec<String>,
    pub years: Vec<String>,
    pub persons: Vec<PersonRow>,
    pub types: Vec<TypeStat>,
    pub total: f64,
    pub count: i64,
    pub entry_count: usize,
    /// 归档里最早 / 最新一笔的时间
    pub oldest: String,
    pub newest: String,
    pub fetched_at: i64,
    /// 当前的人员合并配置（供前端编辑）
    pub persons_cfg: Vec<Person>,
    /// 出现过的角色（供前端选择合并）
    pub known: Vec<KnownChar>,
}

struct Acc {
    key: String,
    name: String,
    merged: bool,
    char_total: HashMap<i64, BTreeMap<String, f64>>,
    months: BTreeMap<String, MonthCell>,
    total: f64,
    count: i64,
}

pub fn build(
    archive: &TaxArchive,
    people: &TaxPeople,
    names: &HashMap<i64, String>,
) -> TaxReport {
    // 角色名称：合并配置里记录的优先，其次复用公共名称缓存
    let mut name_of: HashMap<i64, String> = HashMap::new();
    for k in &people.known {
        name_of.insert(k.id, k.name.clone());
    }
    for (k, v) in names {
        name_of.entry(*k).or_insert_with(|| v.clone());
    }

    let mut owner: HashMap<i64, String> = HashMap::new();
    let mut cfg_name: HashMap<String, String> = HashMap::new();
    for p in &people.persons {
        for c in &p.characters {
            owner.insert(*c, p.id.clone());
        }
        cfg_name.insert(p.id.clone(), p.name.clone());
    }

    let mut accs: HashMap<String, Acc> = HashMap::new();
    let mut type_totals: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    let mut months_set: BTreeSet<String> = BTreeSet::new();
    let mut oldest = String::new();
    let mut newest = String::new();

    for e in &archive.entries {
        let label = match classify(&e.ref_type) {
            Some(x) => x,
            None => continue,
        };
        let month: String = e.date.chars().take(7).collect();
        if month.len() < 7 {
            continue;
        }
        months_set.insert(month.clone());
        if oldest.is_empty() || e.date < oldest {
            oldest = e.date.clone();
        }
        if newest.is_empty() || e.date > newest {
            newest = e.date.clone();
        }

        let amt = e.amount;
        let (key, pname, merged) = if e.payer_id > 0 {
            match owner.get(&e.payer_id) {
                Some(pid) => (
                    pid.clone(),
                    cfg_name.get(pid).cloned().unwrap_or_default(),
                    true,
                ),
                None => (
                    format!("c{}", e.payer_id),
                    name_of
                        .get(&e.payer_id)
                        .cloned()
                        .unwrap_or_else(|| format!("角色 #{}", e.payer_id)),
                    false,
                ),
            }
        } else {
            ("public".to_string(), "军团公共（未归属）".to_string(), false)
        };

        let acc = accs.entry(key.clone()).or_insert_with(|| Acc {
            key,
            name: pname,
            merged,
            char_total: HashMap::new(),
            months: BTreeMap::new(),
            total: 0.0,
            count: 0,
        });

        let cell = acc.months.entry(month.clone()).or_default();
        cell.tax += amt;
        cell.count += 1;
        *cell.types.entry(label.to_string()).or_insert(0.0) += amt;
        acc.total += amt;
        acc.count += 1;
        if e.payer_id > 0 {
            *acc.char_total.entry(e.payer_id).or_default().entry(month).or_default() += amt;
        }

        let t = type_totals.entry(e.ref_type.clone()).or_insert((0.0, 0));
        t.0 += amt;
        t.1 += 1;
    }

    let mut persons: Vec<PersonRow> = accs
        .into_values()
        .map(|a| {
            let mut characters: Vec<CharRef> = a
                .char_total
                .into_iter()
                .map(|(id, months)| CharRef {
                    id,
                    name: name_of
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| format!("角色 #{id}")),
                    total: months.values().sum(),
                    months,
                })
                .collect();
            characters.sort_by(|x, y| {
                y.total
                    .partial_cmp(&x.total)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            PersonRow {
                key: a.key,
                name: a.name,
                merged: a.merged,
                characters,
                months: a.months,
                total: a.total,
                count: a.count,
            }
        })
        .collect();
    persons.sort_by(|x, y| {
        y.total
            .partial_cmp(&x.total)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let months: Vec<String> = months_set.into_iter().collect();
    let years: Vec<String> = {
        let mut s: BTreeSet<String> = BTreeSet::new();
        for m in &months {
            s.insert(m.chars().take(4).collect());
        }
        s.into_iter().rev().collect()
    };

    let total: f64 = persons.iter().map(|p| p.total).sum();
    let count: i64 = persons.iter().map(|p| p.count).sum();

    let mut types: Vec<TypeStat> = type_totals
        .into_iter()
        .map(|(ref_type, (total, count))| {
            let label = classify(&ref_type).unwrap_or("其他");
            TypeStat {
                label: label.to_string(),
                ref_type,
                total,
                count,
            }
        })
        .collect();
    types.sort_by(|a, b| {
        b.total
            .partial_cmp(&a.total)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // 供合并界面使用的角色列表：配置里记录的角色 + 流水里出现但尚未记录的角色
    let mut known: Vec<KnownChar> = people.known.clone();
    let have: std::collections::HashSet<i64> = known.iter().map(|k| k.id).collect();
    for p in &persons {
        for c in &p.characters {
            if !have.contains(&c.id) {
                known.push(KnownChar {
                    id: c.id,
                    name: c.name.clone(),
                });
            }
        }
    }
    known.sort_by(|a, b| a.name.cmp(&b.name));

    TaxReport {
        months,
        years,
        persons,
        types,
        total,
        count,
        entry_count: archive.entries.len(),
        oldest,
        newest,
        fetched_at: archive.fetched_at,
        persons_cfg: people.persons.clone(),
        known,
    }
}

pub fn validate_people(persons: &mut [Person]) -> Result<(), &'static str> {
    let mut ids = BTreeSet::new();
    let mut members = BTreeSet::new();
    for p in persons {
        if p.id.is_empty() { p.id = format!("p{}", crate::random_state()); }
        if !ids.insert(p.id.clone()) || p.name.trim().is_empty() || p.characters.is_empty() {
            return Err("成员编号重复或名称、角色为空");
        }
        if p.characters.iter().any(|&id| id <= 0 || !members.insert(id)) {
            return Err("角色编号无效或重复归属");
        }
    }
    Ok(())
}
