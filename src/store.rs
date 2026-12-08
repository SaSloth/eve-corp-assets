use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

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

pub struct Store {
    pub dir: PathBuf,
}

/// 随代码一起提交的默认配置：新机器首次启动时直接落地，免去重新配置建制
const SEEDS: [(&str, &str); 3] = [
    ("config.json", include_str!("../data/config.json")),
    ("doctrine.json", include_str!("../data/doctrine.json")),
    ("tax_people.json", include_str!("../data/tax_people.json")),
];

impl Store {
    pub fn new() -> Store {
        let dir = if let Ok(custom) = std::env::var("ECAS_DATA_DIR") {
            PathBuf::from(custom)
        } else {
            let base = std::env::var("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("."));
            base.join("EveCorpAssets")
        };
        let _ = fs::create_dir_all(&dir);
        for (name, content) in SEEDS {
            let path = dir.join(name);
            if !path.exists() {
                let _ = fs::write(path, content);
            }
        }
        Store { dir }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn load<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        fs::read_to_string(self.path(name))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save<T: Serialize>(&self, name: &str, value: &T) {
        let tmp = self.path(&format!("{name}.tmp"));
        if serde_json::to_string(value)
            .ok()
            .and_then(|s| fs::write(&tmp, s).ok())
            .is_some()
        {
            let _ = fs::rename(tmp, self.path(name));
        }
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
