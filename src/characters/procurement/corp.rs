//! Corporation fits are local doctrines or EFT copies. Neither changes fleet targets.
use super::*;
use crate::doctrine::{self, FitConfig};

fn imported(text: &str) -> Result<FitConfig> {
    let text = text.trim().trim_start_matches('\u{feff}').trim();
    let header = text
        .lines()
        .next()
        .and_then(|s| s.strip_prefix('[')?.strip_suffix(']'))
        .and_then(|s| s.split_once([',', '，']))
        .ok_or("请粘贴包含 [舰型, 配置名] 的完整 EFT")?;
    let (hull, name) = (header.0.trim(), header.1.trim());
    if hull.is_empty()
        || name.is_empty()
        || text.lines().skip(1).any(|line| {
            let line = line.trim();
            line.starts_with('[') && line.contains([',', '，']) && line.ends_with(']')
        })
    {
        return Err("一次只导入一份完整的军团配置".into());
    }
    Ok(FitConfig {
        name: name.into(),
        ship_name: hull.into(),
        text: text.into(),
        ..Default::default()
    })
}

// Resolve only item names that are missing locally. Do not send doctrine names or quantities.
fn resolve(
    c: &FitConfig,
    names: &Names,
    is_ship: impl FnOnce(i64) -> Result<bool>,
    lookup: impl FnOnce(&[String]) -> HashMap<String, (i64, String)>,
) -> Result<Fit> {
    let lines = doctrine::parse_body(&c.text);
    if lines.is_empty() || lines.iter().any(|l| l.qty <= 0 || l.qty > i32::MAX as i64) {
        return Err("配置缺少装备或数量无效".into());
    }
    let mut ids: HashMap<_, _> = names
        .iter()
        .filter(|(id, _)| **id > 0 && **id < 10_000_000)
        .map(|(id, n)| (n.to_ascii_lowercase(), (*id, n.clone())))
        .collect();
    let hull = c.ship_name.trim();
    let mut unknown: Vec<_> = std::iter::once(hull)
        .chain(lines.iter().map(|x| x.name.as_str()))
        .filter(|n| !ids.contains_key(&n.to_ascii_lowercase()))
        .map(str::to_owned)
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        ids.extend(lookup(&unknown));
    }
    unknown.retain(|n| !ids.contains_key(&n.to_ascii_lowercase()));
    if !unknown.is_empty() {
        return Err(format!(
            "配置未加入，请核对未识别的物品或网络连接：{}",
            unknown.join("、")
        ));
    }
    let (ship_type_id, hull_name) = &ids[&hull.to_ascii_lowercase()];
    if !is_ship(*ship_type_id)? || (c.type_id > 0 && *ship_type_id != c.type_id) {
        return Err("船体与舰型不匹配，请核对配置标题".into());
    }
    let mut items = BTreeMap::new();
    for line in lines {
        let (type_id, name) = &ids[&line.name.to_ascii_lowercase()];
        if *type_id == *ship_type_id {
            return Err("装备中重复列出了船体，请先移除多余的船体行".into());
        }
        let part = items.entry(*type_id).or_insert_with(|| Part {
            type_id: *type_id,
            name: name.clone(),
            quantity: 0,
        });
        part.quantity = part
            .quantity
            .checked_add(line.qty)
            .filter(|n| *n <= i32::MAX as i64)
            .ok_or("物品数量异常")?;
    }
    Ok(Fit {
        fitting_id: 0,
        ship_type_id: *ship_type_id,
        hull: hull_name.clone(),
        name: c.name.clone(),
        items: items.into_values().collect(),
    })
}

fn read_imports(path: &Path) -> Result<BTreeMap<String, Fit>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&protect(&bytes, false)?)
            .map_err(|_| "军团导入配置损坏，已保留原文件".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err("无法读取军团导入配置".into()),
    }
}

fn add(tasks: &mut Vec<Task>, key: &str, fit: Fit, qty: i64) -> Result<String> {
    if !complete(&fit) || !(1..=100000).contains(&qty) {
        return Err("请检查配置和采购数量".into());
    }
    if tasks
        .iter()
        .any(|t| !t.done && t.corp_key.as_deref() == Some(key))
    {
        return Err("此军团配置已在待办中，请直接修改数量".into());
    }
    let id = crate::random_state();
    tasks.insert(
        0,
        Task {
            id: id.clone(),
            owner: 0,
            corp_key: Some(key.into()),
            pilot: if key.starts_with("eft:") {
                "军团配置 · EFT 导入"
            } else {
                "军团配置 · 建制检查"
            }
            .into(),
            fit,
            qty,
            done: false,
            updated: now(),
        },
    );
    Ok(id)
}

pub(super) fn execute(shared: &Shared, state: &State, v: Value) -> Result<Value> {
    let action = v["action"].as_str().unwrap_or("");
    let key = v["key"].as_str().unwrap_or("");
    let doctrines = state.lock().unwrap().doctrine.configs.clone();
    let convert = |c: &FitConfig| {
        let (names, ships, agent) = {
            let a = state.lock().unwrap();
            (a.names.clone(), a.ship_types.clone(), a.agent.clone())
        };
        resolve(
            c,
            &names,
            |id| {
                if ships.contains(&id) {
                    return Ok(true);
                }
                let (known, checked) = esi::resolve_ship_types(&agent, &[id]);
                if !checked.contains(&id) {
                    return Err("暂时无法核对舰型，请稍后重试".into());
                }
                Ok(known.contains(&id))
            },
            |missing| esi::resolve_type_ids(&agent, missing),
        )
    };
    // Do network work before locking the private purchase files.
    let mut candidate = match action {
        "corp_import" => Some(convert(&imported(
            v["text"].as_str().ok_or("请粘贴 EFT")?,
        )?)?),
        "corp_add" if key.starts_with("doc:") => {
            let mut found = doctrines
                .iter()
                .filter(|c| Some(c.id.as_str()) == key.strip_prefix("doc:"));
            let c = found.next().ok_or("建制已变更，请刷新列表")?;
            if found.next().is_some() {
                return Err("建制编号重复，请重新保存建制".into());
            }
            Some(convert(c)?)
        }
        _ => None,
    };
    let a = shared.lock().unwrap();
    let file = a.file.with_file_name("ecas-corp-fits.dat");
    let mut imports = read_imports(&file)?;
    let mut selected = String::new();
    match action {
        "corp_list" => (),
        "corp_import" => {
            let fit = candidate.take().ok_or("请输入装配")?;
            if imports.values().any(|x| {
                x.name.eq_ignore_ascii_case(&fit.name) && x.ship_type_id == fit.ship_type_id
            }) {
                return Err("已导入同名同舰型配置，请更名或移除旧副本".into());
            }
            selected = format!("eft:{}", crate::random_state());
            imports.insert(selected.clone(), fit);
            save(&file, &imports)?;
        }
        "corp_remove" => {
            imports.remove(key).ok_or("只能移除已导入的 EFT 副本")?;
            save(&file, &imports)?;
        }
        "corp_add" => {
            let fit = candidate
                .or_else(|| imports.get(key).cloned())
                .ok_or("配置已变更，请刷新")?;
            let path = a.file.with_file_name("ecas-procurement.dat");
            let mut tasks = read_tasks(&path)?;
            let task_id = add(&mut tasks, key, fit, v["qty"].as_i64().unwrap_or(1))?;
            save(&path, &tasks)?;
            return Ok(json!({"task_id":task_id,"tasks":tasks}));
        }
        _ => return Err("未知军团配置操作".into()),
    }
    let catalog:Vec<_>=doctrines.iter().map(|c|json!({"id":format!("doc:{}",c.id),"name":c.name,"hull":c.ship_name,"ready":true,"origin":"建制检查"}))
        .chain(imports.iter().map(|(key,f)|json!({"id":key,"name":f.name,"hull":f.hull,"ready":complete(f),"origin":"EFT 导入"}))).collect();
    Ok(json!({"catalog":catalog,"selected":selected}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corporate_eft_and_private_fit_are_independent() {
        let c =
            imported("[Curse, Sample]\nGun, Crystal\nGun, Crystal\n[Empty Med slot]\nCrystal x4")
                .unwrap();
        let names = Names::from([(20125, "Curse".into()), (10, "Gun".into())]);
        let is_ship = |id| Ok(id == 20125);
        assert!(resolve(&c, &names, is_ship, |_| HashMap::new()).is_err());
        let invalid = imported("[Gun, Test]\nCurse").unwrap();
        assert!(resolve(&invalid, &names, is_ship, |_| HashMap::new()).is_err());
        let fit = resolve(&c, &names, is_ship, |missing| {
            assert_eq!(missing, ["Crystal"]);
            HashMap::from([("crystal".into(), (11, "Crystal".into()))])
        })
        .unwrap();
        assert_eq!(fit.items.len(), 2);
        assert_eq!(fit.items[0].quantity, 2);
        assert_eq!(fit.items[1].quantity, 6);
        let mut tasks = vec![Task {
            id: "p".into(),
            corp_key: None,
            owner: 1,
            pilot: "test".into(),
            fit: fit.clone(),
            done: false,
            updated: 0,
            qty: 1,
        }];
        let mut old = serde_json::to_value(&tasks[0]).unwrap();
        old.as_object_mut().unwrap().remove("corp_key");
        assert!(serde_json::from_value::<Task>(old)
            .unwrap()
            .corp_key
            .is_none());
        add(&mut tasks, "doc:a", fit.clone(), 2).unwrap();
        assert!(add(&mut tasks, "doc:a", fit.clone(), 1).is_err());
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].qty, 2);
        assert_eq!(reconcile(&mut tasks, 1, &[]).len(), 1);
        assert_eq!(tasks[0].fit.name, "Sample");
        assert!(imported("[Curse, A]\nGun\n[Curse, B]\nGun").is_err());
    }
}
