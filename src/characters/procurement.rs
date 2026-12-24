mod corp;
use super::*;
use std::io::Read;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Fit {
    fitting_id: i64,
    ship_type_id: i64,
    name: String,
    #[serde(default)]
    hull: String,
    items: Vec<Part>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Part {
    type_id: i64,
    quantity: i64,
    #[serde(default)]
    name: String,
}
#[derive(Serialize, Deserialize)]
struct Task {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    corp_key: Option<String>,
    id: String,
    owner: i64,
    pilot: String,
    fit: Fit,
    qty: i64,
    done: bool,
    updated: i64,
}

fn read_tasks(path: &Path) -> Result<Vec<Task>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&protect(&bytes, false)?)
            .map_err(|_| "待办资料损坏，已保留原文件".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(_) => Err("无法读取待办资料".into()),
    }
}

fn normalize(fit: &mut Fit, names: &Names) -> Result<()> {
    if fit.fitting_id <= 0 || fit.ship_type_id <= 0 || fit.name.trim().is_empty() {
        return Err("装配资料不完整".into());
    }
    let mut parts = BTreeMap::<i64, i64>::new();
    for p in &fit.items {
        if p.quantity <= 0 || p.type_id <= 0 {
            return Err("装配物品数据异常".into());
        }
        let n = parts.entry(p.type_id).or_default();
        *n = n
            .checked_add(p.quantity)
            .filter(|q| *q <= i32::MAX as i64)
            .ok_or("物品数量异常")?;
    }
    fit.hull = names.get(&fit.ship_type_id).cloned().unwrap_or_default();
    fit.items = parts
        .into_iter()
        .map(|(type_id, quantity)| Part {
            type_id,
            quantity,
            name: names.get(&type_id).cloned().unwrap_or_default(),
        })
        .collect();
    Ok(())
}

fn download_fits(shared: &Shared, cfg: &Config, token: Tokens) -> Result<Vec<Fit>> {
    let token = refresh_if_needed(shared, cfg, token)?;
    let agent = esi::sso_agent();
    let url = format!(
        "{}/characters/{}/fittings/?{}",
        esi::ESI,
        token.character_id,
        esi::DATASOURCE
    );
    let r = esi::request(&agent, "GET", &url, Some(&token.access_token), None)
        .map_err(|_| "连接 ESI 失败，请稍后重试")?;
    match r.status {
        200 => (),
        401 | 403 => return Err("需要授权读取个人装配。请在 EVE 开发者应用中开启 esi-fittings.read_fittings.v1，再为此角色授权。".into()),
        s => return Err(format!("装配读取失败（ESI {s}），未更改待办"))
    }
    let mut fits: Vec<Fit> = serde_json::from_str(&r.body).map_err(|_| "无法解析 ESI 装配")?;
    let ids: HashSet<i64> = fits
        .iter()
        .flat_map(|f| std::iter::once(f.ship_type_id).chain(f.items.iter().map(|p| p.type_id)))
        .collect();
    let names = esi::resolve_public_names(&agent, &ids.into_iter().collect::<Vec<_>>())
        .map_err(|_| "物品名称获取失败，请稍后重试")?;
    for f in &mut fits {
        normalize(f, &names)?;
    }
    fits.sort_by(|a, b| a.name.cmp(&b.name).then(a.fitting_id.cmp(&b.fitting_id)));
    Ok(fits)
}

fn complete(f: &Fit) -> bool {
    !f.hull.is_empty() && !f.items.is_empty() && f.items.iter().all(|p| !p.name.is_empty())
}

fn reconcile(tasks: &mut [Task], owner: i64, fits: &[Fit]) -> Vec<String> {
    let mut issues = Vec::new();
    for t in tasks.iter_mut().filter(|t| t.owner == owner && !t.done) {
        let mut matches = fits.iter().filter(|f| {
            f.ship_type_id == t.fit.ship_type_id
                && if t.fit.fitting_id > 0 {
                    f.fitting_id == t.fit.fitting_id
                } else {
                    f.name.trim().eq_ignore_ascii_case(t.fit.name.trim())
                }
        });
        let reason = match matches.next() {
            None => "未找到对应装配，请检查游戏内个人配置或稍后重试",
            Some(_) if matches.next().is_some() => "有多份同名装配，请在列表中指定一份",
            Some(f) if !complete(f) => "装配为空或有未识别物品，暂不能导出",
            Some(f) => {
                t.fit = f.clone();
                t.updated = now();
                continue;
            }
        };
        issues.push(format!("{} · {}　{reason}", t.fit.hull, t.fit.name));
    }
    issues
}

fn execute(shared: &Shared, cfg: &Config, v: Value) -> Result<Value> {
    let action = v["action"].as_str().unwrap_or("");
    let owner = v["owner"].as_i64().unwrap_or(0);
    if action == "authorize" {
        return shared.lock().unwrap().start(cfg, Some(owner));
    }
    let mut issues = vec![];
    let mut a = shared.lock().unwrap();
    if matches!(action, "sync" | "catalog") {
        a.writable()?;
        let token = a.people.get(&owner).ok_or("请先添加角色")?.token.clone();
        a.busy = true;
        drop(a);
        let result = download_fits(shared, cfg, token);
        a = shared.lock().unwrap();
        a.busy = false;
        let fits = result?;
        a.fittings.insert(owner, fits);
    }
    let path = a.file.with_file_name("ecas-procurement.dat");
    let mut tasks = read_tasks(&path)?;
    let id = v["id"].as_str().unwrap_or("");
    let qty = || {
        v["qty"]
            .as_i64()
            .filter(|n| (1..=100000).contains(n))
            .ok_or("数量须为 1 到 100000 的整数")
    };
    match action {
        "list" | "catalog" => (),
        "sync" => {
            issues = reconcile(&mut tasks, owner, &a.fittings[&owner]);
        }
        "add" | "plan" => {
            let pilot = a
                .people
                .get(&owner)
                .ok_or("角色不存在")?
                .token
                .character_name
                .clone();
            let fit = if action == "add" {
                let fid = v["fitting_id"].as_i64().ok_or("请选择配置")?;
                let f = a
                    .fittings
                    .get(&owner)
                    .and_then(|fs| fs.iter().find(|f| f.fitting_id == fid))
                    .ok_or("请重新读取游戏装配")?;
                if !complete(f) {
                    return Err("装配为空或有未识别物品，请重新读取".into());
                }
                f.clone()
            } else {
                let field = |k: &str| {
                    v[k].as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && s.len() <= 240)
                        .map(str::to_owned)
                        .ok_or("请填写舰型和配置名称")
                };
                Fit {
                    fitting_id: 0,
                    ship_type_id: v["ship_type_id"]
                        .as_i64()
                        .filter(|x| *x > 0)
                        .ok_or("请选择舰型")?,
                    name: field("name")?,
                    hull: field("hull")?,
                    items: vec![],
                }
            };
            if let Some(existing) = tasks.iter_mut().find(|t| {
                !t.done
                    && t.owner == owner
                    && t.fit.ship_type_id == fit.ship_type_id
                    && (if t.fit.fitting_id > 0 && fit.fitting_id > 0 {
                        t.fit.fitting_id == fit.fitting_id
                    } else {
                        t.fit.name.trim().eq_ignore_ascii_case(fit.name.trim())
                    })
            }) {
                if existing.fit.fitting_id != 0 || fit.fitting_id == 0 {
                    return Err("此配置已在待办中，请直接修改数量".into());
                }
                existing.fit = fit;
                existing.updated = now();
            } else {
                tasks.insert(
                    0,
                    Task {
                        corp_key: None,
                        id: crate::random_state(),
                        owner,
                        pilot,
                        updated: if fit.fitting_id > 0 { now() } else { 0 },
                        fit,
                        qty: qty()?,
                        done: false,
                    },
                );
            }
        }
        "done" | "qty" | "remove" => {
            let idx = tasks
                .iter()
                .position(|t| t.id == id)
                .ok_or("待办不存在，请刷新")?;
            match action {
                "done" => tasks[idx].done = v["done"].as_bool().ok_or("状态不正确")?,
                "qty" => tasks[idx].qty = qty()?,
                _ => {
                    tasks.remove(idx);
                }
            }
        }
        "clear_done" => tasks.retain(|t| !t.done),
        _ => return Err("未知待办操作".into()),
    }
    if !matches!(action, "list" | "catalog") {
        save(&path, &tasks)?
    }
    let pilots: Vec<_> = a
        .people
        .iter()
        .map(|(id, p)| json!({"id":id,"name":p.token.character_name}))
        .collect();
    let owner = if owner > 0 {
        owner
    } else {
        tasks
            .iter()
            .find(|t| !t.done && a.people.contains_key(&t.owner))
            .map(|t| t.owner)
            .or_else(|| a.people.keys().next().copied())
            .unwrap_or(0)
    };
    let catalog: Vec<_> = a
        .fittings
        .get(&owner)
        .into_iter()
        .flatten()
        .map(|f| json!({"id":f.fitting_id,"name":f.name,"hull":f.hull,"ready":complete(f)}))
        .collect();
    Ok(
        json!({"tasks":tasks,"pilots":pilots,"catalog":catalog,"catalog_owner":owner,"loaded":a.fittings.contains_key(&owner),"issues":issues}),
    )
}

pub(super) fn handle(mut req: Request, shared: &Shared, cfg: &Config, state: &State) {
    let result = match req.method().as_str() {
        "GET" => execute(shared, cfg, json!({"action":"list"})),
        "POST" => serde_json::from_reader(req.as_reader().take(131072))
            .map_err(|_| "请求格式错误".to_string())
            .and_then(|v: Value| {
                if v["action"].as_str().is_some_and(|x| x.starts_with("corp_")) {
                    corp::execute(shared, state, v)
                } else {
                    execute(shared, cfg, v)
                }
            }),
        _ => Err("不支持的请求".into()),
    };
    match result {
        Ok(data) => crate::json(req, 200, data),
        Err(e) => crate::json(req, 400, json!({"error":e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Fit {
        let mut f:Fit=serde_json::from_value(json!({"name":"Sample","ship_type_id":20125,"fitting_id":15,
        "items":[{"flag":"HiSlot1","type_id":10,"quantity":1},{"flag":"Cargo","type_id":10,"quantity":4}]})).unwrap();
        normalize(
            &mut f,
            &Names::from([(20125, "Curse".into()), (10, "Module".into())]),
        )
        .unwrap();
        f
    }
    #[test]
    fn fit_only_matches_its_owner_hull_and_unique_name() {
        let f = sample();
        assert_eq!(f.items.len(), 1);
        assert_eq!(f.items[0].quantity, 5);
        let mut plan = f.clone();
        plan.fitting_id = 0;
        plan.items.clear();
        let mut tasks = [Task {
            corp_key: None,
            id: "test".into(),
            owner: 1,
            pilot: "Pilot".into(),
            fit: plan,
            qty: 2,
            done: false,
            updated: 0,
        }];
        reconcile(&mut tasks, 2, &[f.clone()]);
        assert_eq!(tasks[0].updated, 0);
        let mut other = f.clone();
        other.ship_type_id = 123;
        assert_eq!(reconcile(&mut tasks, 1, &[other]).len(), 1);
        let mut other = f.clone();
        other.name = "Different".into();
        assert_eq!(reconcile(&mut tasks, 1, &[other]).len(), 1);
        let mut other = f.clone();
        other.fitting_id = 16;
        assert_eq!(
            reconcile(&mut tasks, 1, &[f.clone(), other.clone()]).len(),
            1
        );
        assert_eq!(tasks[0].updated, 0);
        assert!(reconcile(&mut tasks, 1, &[f]).is_empty());
        assert_eq!(tasks[0].fit.fitting_id, 15);
        assert!(tasks[0].updated > 0);
        assert_eq!(reconcile(&mut tasks, 1, &[other]).len(), 1);
        assert_eq!(tasks[0].fit.fitting_id, 15);
    }
    #[test]
    fn encrypted_tasks_survive_restart_and_hide_tokens() {
        let dir = std::env::temp_dir().join(crate::random_state());
        fs::create_dir(&dir).unwrap();
        let shared = open(&dir);
        let cfg = Config {
            client_id: "id".into(),
            client_secret: "secret".into(),
            ..Default::default()
        };
        shared
            .lock()
            .unwrap()
            .attach(Tokens {
                character_id: 1,
                character_name: "Pilot".into(),
                access_token: "hidden-token".into(),
                refresh_token: "hidden-refresh".into(),
                expires_at: 0,
            })
            .unwrap();
        let act = |v| execute(&shared, &cfg, v);
        let url = act(json!({"action":"authorize","owner":1})).unwrap();
        assert!(url["url"]
            .as_str()
            .unwrap()
            .contains("esi-fittings.read_fittings.v1"));
        assert!(!url.to_string().contains("secret"));
        let plan = json!({"action":"plan","owner":1,"ship_type_id":20125,"hull":"Curse","name":"Sample","qty":1});
        let data = act(plan.clone()).unwrap();
        assert!(act(plan).is_err());
        assert!(!data.to_string().contains("hidden-"));
        let id = &data["tasks"][0]["id"];
        assert!(act(json!({"action":"qty","id":id,"qty":0})).is_err());
        act(json!({"action":"qty","id":id,"qty":3})).unwrap();
        shared.lock().unwrap().fittings.insert(1, vec![sample()]);
        let data = act(json!({"action":"add","owner":1,"fitting_id":15,"qty":1})).unwrap();
        assert_eq!(data["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(data["tasks"][0]["fit"]["items"][0]["quantity"], 5);
        let saved = execute(&open(&dir), &cfg, json!({"action":"list"})).unwrap();
        assert_eq!(saved["tasks"][0]["qty"], 3);
        let file = dir.join("ecas-procurement.dat");
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&fs::read(&file).unwrap()).contains("Sample"));
        act(json!({"action":"done","id":id,"done":true})).unwrap();
        let data = act(json!({"action":"clear_done"})).unwrap();
        assert!(data["tasks"].as_array().unwrap().is_empty());
        fs::remove_file(file).unwrap();
        fs::remove_file(dir.join("ecas-characters.dat")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
