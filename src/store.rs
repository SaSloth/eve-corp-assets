use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_minutes: u64,
    pub region_id: i64,
    pub port: u16,
    /// 机库 1-7 的自定义名称（不同军团不同）
    #[serde(default = "default_hangar_names")]
    pub hangar_names: Vec<String>,
}

/// 默认机库名称（可在页面里按军团修改）
pub fn default_hangar_names() -> Vec<String> {
    ["共享", "散打", "生产", "建制", "工业", "旗舰", "机密"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            client_id: String::new(),
            client_secret: String::new(),
            refresh_minutes: 30,
            region_id: 10000002,
            port: 17893,
            hangar_names: default_hangar_names(),
        }
    }
}

impl Config {
    pub fn configured(&self) -> bool {
        !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub character_id: i64,
    pub character_name: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct AssetItem {
    pub item_id: i64,
    pub type_id: i64,
    #[serde(default)]
    pub location_id: i64,
    #[serde(default)]
    pub location_type: String,
    #[serde(default)]
    pub location_flag: String,
    #[serde(default)]
    pub quantity: i64,
    #[serde(default)]
    pub is_singleton: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Wallet {
    pub division: i64,
    pub balance: f64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Snapshot {
    pub fetched_at: i64,
    pub corp_id: i64,
    pub corp_name: String,
    pub character_name: String,
    pub assets: Vec<AssetItem>,
    pub wallets: Vec<Wallet>,
    #[serde(default)]
    pub wallet_locked: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Price {
    #[serde(default)]
    pub sell_min: f64,
    #[serde(default)]
    pub buy_max: f64,
}

impl Price {
    pub fn value(&self) -> f64 {
        if self.sell_min > 0.0 {
            self.sell_min
        } else {
            self.buy_max
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct PriceBook {
    pub fetched_at: i64,
    pub region_id: i64,
    pub prices: HashMap<i64, Price>,
}

/// 钱包流水中的税 / 费条目（本地累积，ESI 只保留约 30 天，靠这里攒成月度报表）
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TaxEntry {
    /// 钱包流水 id，用于去重
    pub id: i64,
    /// ISO 时间字符串，月份取前 7 位
    pub date: String,
    pub ref_type: String,
    pub amount: f64,
    #[serde(default)]
    pub first_party_id: i64,
    #[serde(default)]
    pub second_party_id: i64,
    #[serde(default)]
    pub context_id: i64,
    #[serde(default)]
    pub context_id_type: String,
    #[serde(default)]
    pub reason: String,
    /// 所在钱包分部
    #[serde(default)]
    pub division: i64,
    /// 缴纳该笔税费的角色，0 表示无法归属到个人（如军团市场费用）
    #[serde(default)]
    pub payer_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TaxArchive {
    pub fetched_at: i64,
    /// 所属军团；重新授权到别的军团时清空旧数据
    #[serde(default)]
    pub corp_id: i64,
    /// 各分部已扫描到的最旧流水 id，用于增量拉取
    #[serde(default)]
    pub oldest: HashMap<i64, i64>,
    #[serde(default)]
    pub entries: Vec<TaxEntry>,
}

/// 流水里出现过的角色（含名称），用于合并界面选择
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct KnownChar {
    pub id: i64,
    pub name: String,
}

/// 一个"人"可对应多个角色
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Person {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub characters: Vec<i64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TaxPeople {
    #[serde(default)]
    pub persons: Vec<Person>,
    #[serde(default)]
    pub known: Vec<KnownChar>,
}

/// 物品类型分类缓存：resolved 为已查询过的 type_id，ships 为其中 category=Ship 的
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ShipCache {
    #[serde(default)]
    pub resolved: Vec<i64>,
    #[serde(default)]
    pub ships: Vec<i64>,
}

/// 所有配置、授权与缓存数据都放在这一个 SQLite 文件里，随代码一起提交。
pub struct Store {
    /// SDE 原始属性等大文件的存放目录（不进数据库）
    pub dir: PathBuf,
    db: Mutex<Connection>,
}

/// 需要迁移进数据库的旧版 JSON 文件
const LEGACY_KEYS: [&str; 10] = [
    "config.json",
    "tokens.json",
    "doctrine.json",
    "tax_people.json",
    "snapshot.json",
    "prices.json",
    "names.json",
    "ship_cache.json",
    "ship_names.json",
    "tax_journal.json",
];

/// 数据目录：默认 %APPDATA%\EveCorpAssets，可用 ECAS_DATA_DIR 覆盖
fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ECAS_DATA_DIR") {
        return PathBuf::from(custom);
    }
    std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("EveCorpAssets")
}

/// 从可执行文件位置向上找仓库里的 data 目录，便于直接读写被 git 跟踪的 ecas.db
fn repo_data_dir() -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            starts.push(p.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    for start in starts {
        for anc in start.ancestors().take(5) {
            let d = anc.join("data");
            if d.join("ecas.db").exists() || d.join("doctrine.json").exists() {
                return Some(d);
            }
        }
    }
    None
}

impl Store {
    pub fn new() -> Store {
        let dir = data_dir();
        let _ = fs::create_dir_all(&dir);
        let db_path = if let Ok(p) = std::env::var("ECAS_DB_PATH") {
            PathBuf::from(p)
        } else if std::env::var("ECAS_DATA_DIR").is_ok() {
            // 测试/便携模式：数据库跟着数据目录走
            dir.join("ecas.db")
        } else if let Some(repo) = repo_data_dir() {
            repo.join("ecas.db")
        } else {
            dir.join("ecas.db")
        };
        if let Some(parent) = db_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(&db_path)
            .unwrap_or_else(|e| panic!("打开数据库 {} 失败: {e}", db_path.display()));
        let _ = conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        );
        let store = Store {
            dir: dir.clone(),
            db: Mutex::new(conn),
        };
        let mut sources = vec![dir];
        if let Some(parent) = db_path.parent() {
            let p = parent.to_path_buf();
            if !sources.contains(&p) {
                sources.push(p);
            }
        }
        store.migrate(&sources);
        store
    }

    /// 首次建库时把旧版 JSON 数据导入（第二个目录只补充缺失的键）
    fn migrate(&self, extra: &[PathBuf]) {
        let mut db = match self.db.lock() {
            Ok(d) => d,
            Err(_) => return,
        };
        let empty = db
            .query_row("SELECT COUNT(*) FROM kv", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            == 0;
        if !empty {
            return;
        }
        let Ok(tx) = db.transaction() else { return };
        for src in extra {
            for key in LEGACY_KEYS {
                let Ok(text) = fs::read_to_string(src.join(key)) else {
                    continue;
                };
                if serde_json::from_str::<serde_json::Value>(&text).is_err() {
                    continue;
                }
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
                    rusqlite::params![key, text],
                );
            }
        }
        let _ = tx.commit();
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn load<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        self.raw(name)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn raw(&self, name: &str) -> Option<String> {
        let db = self.db.lock().ok()?;
        db.query_row("SELECT value FROM kv WHERE key=?1", [name], |r| r.get(0))
            .ok()
    }

    pub fn save<T: Serialize>(&self, name: &str, value: &T) {
        let Ok(text) = serde_json::to_string(value) else {
            return;
        };
        let Ok(db) = self.db.lock() else { return };
        // 内容没变化就不落盘，避免无意义的数据库改动
        let old: Option<String> = db
            .query_row("SELECT value FROM kv WHERE key=?1", [name], |r| r.get(0))
            .ok();
        if old.as_deref() == Some(text.as_str()) {
            return;
        }
        let _ = db.execute(
            "INSERT INTO kv(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![name, text],
        );
    }

    pub fn log(&self, msg: &str) {
        use std::io::Write;
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path("app.log"))
        {
            let _ = writeln!(f, "{} {}", now(), msg);
        }
    }
}

pub fn now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
