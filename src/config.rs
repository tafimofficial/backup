use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

fn default_true() -> bool {
    true
}
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default)]
    pub config_version: u32,
    pub api_id: i32,
    pub api_hash: String,
    pub proxy_url: String,

    // Backup settings
    pub backup_enabled: bool,
    #[serde(default)]
    pub backup_user_paused: bool,
    pub backup_chat_id: Option<i64>,
    pub backup_chat_title: String,
    pub backup_photos: bool,
    pub backup_videos: bool,
    pub backup_audio: bool,
    pub backup_docs: bool,
    pub backup_wifi_only: bool,
    /// "wifi_and_mobile" | "wifi_only" | "mobile_only"
    pub upload_network: String,
    pub backup_interval_mins: u64,
    pub silent_background: bool,
    pub backup_folders: Vec<String>,
    /// "all_except_excluded" | "only_selected"
    #[serde(default)]
    pub backup_folder_mode: String,
    #[serde(default)]
    pub excluded_folders: Vec<String>,
    /// "original" (Document) | "media" (Photo/Streamable Video)
    pub upload_mode: String,
    pub upload_concurrency: u8,
    pub auto_split_backup: bool,
    pub split_threshold_mb: u64,
    #[serde(default = "default_true")]
    pub upload_json_receipts: bool,

    // Upload provider credentials ("mtproto" | "bot_api" | "custom_api")
    pub upload_provider: String,
    pub bot_token: String,
    pub bot_api_url: String,
    pub bot_chat_id: String,
    pub cloud_bot_token: String,
    /// "auto" | "local_only" | "cloud_only"
    pub bot_route_mode: String,
    pub custom_upload_url: String,
    pub custom_upload_api_key: String,

    // LocalSend & Local API settings
    pub localsend_target_host: String,
    pub localsend_target_port: u16,
    pub localsend_target_scheme: String,
    pub localsend_pin: String,
    pub localsend_alias: String,

    pub local_api_enabled: bool,
    pub local_api_port: u16,
    pub local_api_key: String,
    pub web_access_enabled: bool,

    // UI Theme ("dark" | "light" | "silver_glass") & Private Vault verifier
    pub theme: String,
    pub vault_verifier_hex: String,

    // Cache settings (~2 GB default)
    pub max_cache_mb: u64,
}

impl Default for AppConfig {
    fn default() -> Self {
        let token: String = rand::rng()
            .sample_iter(rand::distr::Alphanumeric)
            .take(24)
            .map(char::from)
            .collect();
        Self {
            config_version: 2,
            api_id: 0,
            api_hash: String::new(),
            proxy_url: String::new(),
            backup_enabled: false,
            backup_user_paused: false,
            backup_chat_id: None,
            backup_chat_title: String::new(),
            backup_photos: true,
            backup_videos: true,
            backup_audio: false,
            backup_docs: false,
            backup_wifi_only: false,
            upload_network: "wifi_and_mobile".to_string(),
            backup_interval_mins: 5,
            silent_background: true,
            backup_folders: Vec::new(),
            backup_folder_mode: "all_except_excluded".to_string(),
            excluded_folders: Vec::new(),
            upload_mode: "original".to_string(),
            upload_concurrency: 1,
            auto_split_backup: false,
            split_threshold_mb: 1900,
            upload_json_receipts: true,
            upload_provider: "mtproto".to_string(),
            bot_token: String::new(),
            bot_api_url: String::new(),
            bot_chat_id: String::new(),
            cloud_bot_token: String::new(),
            bot_route_mode: "auto".to_string(),
            custom_upload_url: String::new(),
            custom_upload_api_key: String::new(),
            localsend_target_host: String::new(),
            localsend_target_port: 53317,
            localsend_target_scheme: "https".to_string(),
            localsend_pin: String::new(),
            localsend_alias: "TeleVault Android".to_string(),
            local_api_enabled: false,
            local_api_port: 8787,
            local_api_key: token,
            web_access_enabled: false,
            theme: "dark".to_string(),
            vault_verifier_hex: String::new(),
            max_cache_mb: 2048,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupRecord {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub status: String,
    pub message: String,
    pub timestamp: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupState {
    #[serde(default)]
    pub state_version: u32,
    pub uploaded_keys: HashSet<String>,
    #[serde(default)]
    pub uploaded_hashes: HashSet<String>,
    #[serde(default)]
    pub uploaded_loose_keys: HashSet<String>,
    #[serde(default)]
    pub remote_synced_msg_ids: HashMap<i64, i32>,
    #[serde(default)]
    pub remote_receipts_count: u64,
    pub failed_keys: Vec<String>,
    pub recent: VecDeque<BackupRecord>,
    pub total_uploaded_count: u64,
    pub total_uploaded_bytes: u64,
}

impl BackupState {
    pub fn push_record(&mut self, rec: BackupRecord) {
        self.recent.push_front(rec);
        while self.recent.len() > 80 {
            self.recent.pop_back();
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    pub ts: u64,
    pub level: String,
    pub msg: String,
}

#[allow(dead_code)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub thumb_dir: PathBuf,
    pub file_cache_dir: PathBuf,
    pub config_path: PathBuf,
    pub session_path: PathBuf,
    pub me_path: PathBuf,
    pub backup_state_path: PathBuf,
    pub drive_path: PathBuf,
    pub stars_path: PathBuf,
    pub faces_path: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf) -> Self {
        let thumb_dir = cache_dir.join("thumbs");
        let file_cache_dir = cache_dir.join("files");
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&thumb_dir);
        let _ = fs::create_dir_all(&file_cache_dir);
        Self {
            config_path: data_dir.join("config.json"),
            session_path: data_dir.join("session.json"),
            me_path: data_dir.join("me.json"),
            backup_state_path: data_dir.join("backup_state.json"),
            drive_path: data_dir.join("cloud_drive.json"),
            stars_path: data_dir.join("stars.json"),
            faces_path: data_dir.join("faces.json"),
            data_dir,
            cache_dir,
            thumb_dir,
            file_cache_dir,
        }
    }
}

pub struct ConfigStore {
    pub paths: AppPaths,
    pub config: RwLock<AppConfig>,
    pub backup_state: RwLock<BackupState>,
    pub logs: RwLock<VecDeque<LogEntry>>,
    pub device_model: String,
    pub sdk_int: i32,
}

impl ConfigStore {
    pub fn load(data_dir: PathBuf, cache_dir: PathBuf, device_model: String, sdk_int: i32) -> Arc<Self> {
        let paths = AppPaths::new(data_dir, cache_dir);
        let mut config: AppConfig = fs::read(&paths.config_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();

        if config.api_id <= 0 || config.api_hash.trim().is_empty() {
            if let (Some(id_str), Some(hash)) = (
                option_env!("TELEVAULT_API_ID"),
                option_env!("TELEVAULT_API_HASH"),
            ) {
                if let Ok(parsed_id) = id_str.trim().parse::<i32>() {
                    if parsed_id > 0 && !hash.trim().is_empty() {
                        config.api_id = parsed_id;
                        config.api_hash = hash.trim().to_string();
                    }
                }
            }
        }

        if config.localsend_alias == "TeleVault Android" && !device_model.is_empty() {
            config.localsend_alias = format!("TeleVault ({device_model})");
        }
        if config.local_api_key.trim().is_empty() {
            config.local_api_key = AppConfig::default().local_api_key;
        }
        if config.config_version < 3 {
            if config.max_cache_mb <= 256 {
                config.max_cache_mb = 2048;
            }
            if config.backup_folder_mode.trim().is_empty() {
                config.backup_folder_mode = if config.backup_folders.is_empty() {
                    "all_except_excluded".to_string()
                } else {
                    "only_selected".to_string()
                };
            }
            config.config_version = 3;
            if paths.config_path.exists() {
                if let Ok(bytes) = serde_json::to_vec_pretty(&config) {
                    let _ = atomic_write(&paths.config_path, &bytes);
                }
            }
        }
        if config.backup_folder_mode.trim().is_empty() {
            config.backup_folder_mode = if config.backup_folders.is_empty() {
                "all_except_excluded".to_string()
            } else {
                "only_selected".to_string()
            };
        }
        if !paths.config_path.exists() {
            if let Ok(bytes) = serde_json::to_vec_pretty(&config) {
                let _ = atomic_write(&paths.config_path, &bytes);
            }
        }

        let mut backup_state: BackupState = fs::read(&paths.backup_state_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();

        if backup_state.state_version < 2 {
            // Recover files previously marked failed by 429 rate limits without retry_after sleep
            backup_state.failed_keys.clear();
            backup_state
                .recent
                .retain(|r| r.status == "ok" || !r.message.contains("429"));
            backup_state.state_version = 2;
            if let Ok(bytes) = serde_json::to_vec(&backup_state) {
                let _ = atomic_write(&paths.backup_state_path, &bytes);
            }
        }

        Arc::new(Self {
            paths,
            config: RwLock::new(config),
            backup_state: RwLock::new(backup_state),
            logs: RwLock::new(VecDeque::with_capacity(120)),
            device_model,
            sdk_int,
        })
    }

    pub fn get_config(&self) -> AppConfig {
        self.config.read().unwrap().clone()
    }

    pub fn save_config(&self, cfg: AppConfig) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&cfg).map_err(std::io::Error::other)?;
        atomic_write(&self.paths.config_path, &bytes)?;
        *self.config.write().unwrap() = cfg;
        Ok(())
    }

    pub fn save_backup_state(&self) -> std::io::Result<()> {
        let snapshot = self.backup_state.read().unwrap().clone();
        let bytes = serde_json::to_vec(&snapshot).map_err(std::io::Error::other)?;
        atomic_write(&self.paths.backup_state_path, &bytes)
    }

    pub fn add_log(&self, level: &str, msg: impl Into<String>) {
        let msg = msg.into();
        match level {
            "ERROR" => log::error!("{msg}"),
            "WARN" => log::warn!("{msg}"),
            _ => log::info!("{msg}"),
        }
        let mut logs = self.logs.write().unwrap();
        logs.push_front(LogEntry {
            ts: now_secs(),
            level: level.to_string(),
            msg,
        });
        while logs.len() > 120 {
            logs.pop_back();
        }
    }

    pub fn get_logs(&self) -> Vec<LogEntry> {
        self.logs.read().unwrap().iter().cloned().collect()
    }
}
