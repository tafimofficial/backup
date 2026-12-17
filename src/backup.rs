use crate::platform as android_bridge;
use crate::config::{now_secs, BackupRecord, ConfigStore};
use crate::localsend::{
    is_local_bot_server_reachable, upload_to_custom_api, upload_via_bot_api,
};
use crate::telegram::TelegramManager;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify, RwLock};

#[derive(Clone, Debug, Serialize)]
pub struct DeviceFolderStat {
    pub name: String,
    pub folder_path: String,
    pub sample_path: String,
    pub count: usize,
    pub total_bytes: u64,
    pub photos: usize,
    pub videos: usize,
    pub other: usize,
    pub included: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BackupStatusSnapshot {
    pub enabled: bool,
    pub running: bool,
    pub target_chat_id: Option<i64>,
    pub target_chat_title: String,
    pub upload_provider: String,
    pub state_label: String,
    pub current_file: Option<String>,
    pub pending_count: usize,
    pub queue_total: usize,
    pub queue_done_in_run: usize,
    pub total_uploaded_count: u64,
    pub total_uploaded_bytes: u64,
    pub failed_count: usize,
    pub last_scan_ts: u64,
    pub last_error: Option<String>,
    pub wifi_connected: bool,
    pub recent: Vec<BackupRecord>,
}

pub struct BackupEngine {
    config: Arc<ConfigStore>,
    tg: Arc<TelegramManager>,
    notify: Notify,
    run_lock: Mutex<()>,
    live: RwLock<LiveProgress>,
    pending_cache: RwLock<(u64, usize)>,
}

#[derive(Clone, Default)]
struct LiveProgress {
    running: bool,
    state_label: String,
    current_file: Option<String>,
    queue_total: usize,
    queue_done_in_run: usize,
    last_scan_ts: u64,
    last_error: Option<String>,
}

impl BackupEngine {
    pub fn new(config: Arc<ConfigStore>, tg: Arc<TelegramManager>) -> Arc<Self> {
        Arc::new(Self {
            config,
            tg,
            notify: Notify::new(),
            run_lock: Mutex::new(()),
            live: RwLock::new(LiveProgress {
                state_label: "Idle".to_string(),
                ..Default::default()
            }),
            pending_cache: RwLock::new((0, 0)),
        })
    }

    pub async fn invalidate_pending_cache(&self) {
        *self.pending_cache.write().await = (0, 0);
    }

    pub fn trigger_scan(&self) {
        self.notify.notify_one();
    }

    pub fn start_background_loop(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            loop {
                let cfg = engine.config.get_config();
                if cfg.backup_enabled {
                    engine.sync_once(false).await;
                } else {
                    android_bridge::set_backup_service_state(
                        false,
                        "Auto-Backup paused",
                        cfg.backup_interval_mins,
                        &cfg.upload_network,
                        cfg.silent_background,
                    );
                }
                let wait_secs = engine.config.get_config().backup_interval_mins.clamp(1, 1440) * 60;
                tokio::select! {
                    _ = engine.notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
                }
            }
        });
    }

    pub async fn status(&self) -> BackupStatusSnapshot {
        let cfg = self.config.get_config();
        let live = self.live.read().await.clone();
        let st = self.config.backup_state.read().unwrap().clone();
        let wifi = tokio::task::spawn_blocking(android_bridge::is_wifi_connected)
            .await
            .unwrap_or(false);

        let target_label = if cfg.upload_provider == "bot_api" && !cfg.bot_chat_id.trim().is_empty() {
            cfg.bot_chat_id.clone()
        } else {
            cfg.backup_chat_title.clone()
        };

        let pending_count = if live.running {
            live.queue_total.saturating_sub(live.queue_done_in_run)
        } else {
            let now = now_secs();
            let (cached_ts, cached_cnt) = *self.pending_cache.read().await;
            if now.saturating_sub(cached_ts) < 10 && cached_ts > 0 {
                cached_cnt
            } else {
                let cfg_clone = cfg.clone();
                let st_clone = st.clone();
                let computed = tokio::task::spawn_blocking(move || {
                    scan_media_for_config(&cfg_clone)
                        .map(|list| filter_pending_items(&cfg_clone, &st_clone, list).len())
                        .unwrap_or(cached_cnt)
                })
                .await
                .unwrap_or(cached_cnt);
                *self.pending_cache.write().await = (now, computed);
                computed
            }
        };

        BackupStatusSnapshot {
            enabled: cfg.backup_enabled,
            running: live.running,
            target_chat_id: cfg.backup_chat_id,
            target_chat_title: target_label,
            upload_provider: cfg.upload_provider,
            state_label: if !cfg.backup_enabled {
                "Paused".to_string()
            } else {
                live.state_label
            },
            current_file: live.current_file,
            pending_count,
            queue_total: live.queue_total,
            queue_done_in_run: live.queue_done_in_run,
            total_uploaded_count: st.total_uploaded_count,
            total_uploaded_bytes: st.total_uploaded_bytes,
            failed_count: st.failed_keys.len(),
            last_scan_ts: live.last_scan_ts,
            last_error: live.last_error,
            wifi_connected: wifi,
            recent: st.recent.into_iter().collect(),
        }
    }

    pub async fn retry_failed(&self) {
        {
            let mut st = self.config.backup_state.write().unwrap();
            st.failed_keys.clear();
        }
        let _ = self.config.save_backup_state();
        self.invalidate_pending_cache().await;
        self.trigger_scan();
    }

    pub async fn sync_once(&self, manual: bool) {
        let Ok(_guard) = self.run_lock.try_lock() else {
            return;
        };

        let cfg = self.config.get_config();
        if !cfg.backup_enabled && !manual {
            android_bridge::set_backup_service_state(
                false,
                "Auto-Backup paused",
                cfg.backup_interval_mins,
                &cfg.upload_network,
                cfg.silent_background,
            );
            return;
        }

        if cfg.upload_provider == "mtproto" && cfg.backup_chat_id.is_none() {
            let mut live = self.live.write().await;
            live.state_label = "Select a backup channel".to_string();
            live.last_error = Some("No backup channel selected".to_string());
            return;
        }
        if cfg.upload_provider == "bot_api" {
            let has_local = !cfg.bot_token.trim().is_empty();
            let has_cloud = !cfg.cloud_bot_token.trim().is_empty();
            if !has_local && !has_cloud {
                let mut live = self.live.write().await;
                live.state_label = "Bot Token needed".to_string();
                live.last_error = Some("Enter Local Bot #1 or Cloud Bot #2 token".to_string());
                return;
            }
            if cfg.bot_chat_id.trim().is_empty() && cfg.backup_chat_id.is_none() {
                let mut live = self.live.write().await;
                live.state_label = "Channel ID needed".to_string();
                live.last_error = Some("Enter Private Channel ID (-100... or @channel)".to_string());
                return;
            }
        }

        let net_type = tokio::task::spawn_blocking(android_bridge::get_network_type)
            .await
            .unwrap_or_else(|_| "none".to_string());
        if !manual {
            if let Some(wait_reason) = check_network_blocked(&cfg, &net_type) {
                let mut live = self.live.write().await;
                live.state_label = wait_reason.to_string();
                live.running = false;
                android_bridge::set_backup_service_state(
                    true,
                    wait_reason,
                    cfg.backup_interval_mins,
                    &cfg.upload_network,
                    cfg.silent_background,
                );
                return;
            }
        }

        if cfg.upload_provider == "mtproto" && !self.tg.session.has_auth_key() {
            let mut live = self.live.write().await;
            live.state_label = "Login required".to_string();
            return;
        }

        {
            let mut live = self.live.write().await;
            live.running = true;
            live.state_label = "Scanning phone media...".to_string();
            live.last_error = None;
        }

        let cfg_scan = cfg.clone();
        let scanned = tokio::task::spawn_blocking(move || scan_media_for_config(&cfg_scan))
        .await;

        let items = match scanned {
            Ok(Ok(list)) => list,
            Ok(Err(e)) => {
                let mut live = self.live.write().await;
                live.running = false;
                live.state_label = "Scan error (check permissions)".to_string();
                live.last_error = Some(e.clone());
                self.config.add_log("WARN", format!("Media scan failed: {e}"));
                return;
            }
            Err(e) => {
                let mut live = self.live.write().await;
                live.running = false;
                live.last_error = Some(format!("{e}"));
                return;
            }
        };

        let pending = {
            let st = self.config.backup_state.read().unwrap();
            filter_pending_items(&cfg, &st, items)
        };

        let total = pending.len();
        {
            let mut live = self.live.write().await;
            live.last_scan_ts = now_secs();
            live.queue_total = total;
            live.queue_done_in_run = 0;
        }

        if total == 0 {
            *self.pending_cache.write().await = (now_secs(), 0);
            let mut live = self.live.write().await;
            live.running = false;
            live.current_file = None;
            live.state_label = "All media backed up".to_string();
            if cfg.backup_enabled {
                android_bridge::set_backup_service_state(
                    true,
                    "All phone photos & videos backed up",
                    cfg.backup_interval_mins,
                    &cfg.upload_network,
                    cfg.silent_background,
                );
            }
            return;
        }

        self.config
            .add_log("INFO", format!("Auto-Backup found {total} pending media file(s)"));

        let local_online_once = if cfg.upload_provider == "bot_api"
            && cfg.bot_route_mode == "auto"
            && !cfg.bot_api_url.trim().is_empty()
            && !cfg.bot_token.trim().is_empty()
        {
            Some(is_local_bot_server_reachable(&cfg.bot_api_url).await)
        } else {
            None
        };

        let mut consecutive_transient = 0u32;
        for (idx, item) in pending.into_iter().enumerate() {
            let latest_cfg = self.config.get_config();
            if !latest_cfg.backup_enabled && !manual {
                break;
            }
            if !manual {
                let cur_net = tokio::task::spawn_blocking(android_bridge::get_network_type)
                    .await
                    .unwrap_or_else(|_| "none".to_string());
                if let Some(wait_reason) = check_network_blocked(&latest_cfg, &cur_net) {
                    let mut live = self.live.write().await;
                    live.state_label = wait_reason.to_string();
                    break;
                }
            }

            {
                let mut live = self.live.write().await;
                live.current_file = Some(item.name.clone());
                live.queue_done_in_run = idx;
                live.state_label = format!("Uploading {}/{}: {}", idx + 1, total, item.name);
            }
            android_bridge::set_backup_service_state(
                latest_cfg.backup_enabled,
                &format!("Backing up {}/{}: {}", idx + 1, total, item.name),
                latest_cfg.backup_interval_mins,
                &latest_cfg.upload_network,
                latest_cfg.silent_background,
            );

            let upload_started = tokio::time::Instant::now();
            let path = Path::new(&item.path);
            let split_limit_bytes = latest_cfg.split_threshold_mb.max(10) * 1024 * 1024;
            let res = if latest_cfg.auto_split_backup && item.size > split_limit_bytes {
                upload_split_item(
                    &self.tg,
                    &latest_cfg,
                    &self.config.paths.file_cache_dir,
                    path,
                    &item.name,
                    &item.mime,
                    item.size,
                    split_limit_bytes,
                    local_online_once,
                )
                .await
            } else {
                upload_single_item(
                    &self.tg,
                    &latest_cfg,
                    path,
                    &item,
                    local_online_once,
                )
                .await
            };

            let key = dedup_key(&item.name, item.size, item.date_modified);
            match res {
                Ok(msg) => {
                    consecutive_transient = 0;
                    {
                        let mut st = self.config.backup_state.write().unwrap();
                        st.uploaded_keys.insert(key);
                        st.total_uploaded_count += 1;
                        st.total_uploaded_bytes += item.size;
                        st.push_record(BackupRecord {
                            name: item.name.clone(),
                            kind: item.kind.clone(),
                            size: item.size,
                            status: "ok".to_string(),
                            message: msg,
                            timestamp: now_secs(),
                        });
                    }
                    let _ = self.config.save_backup_state();

                    // Gentle pacing (~2.4s min interval) prevents Telegram 429 flood bursts!
                    let elapsed = upload_started.elapsed();
                    if elapsed < Duration::from_millis(2400) {
                        tokio::time::sleep(Duration::from_millis(2400) - elapsed).await;
                    }
                }
                Err(err) if err.starts_with("DEFER:") => {
                    let clean = err.trim_start_matches("DEFER:").to_string();
                    self.config
                        .add_log("INFO", format!("Deferred {}: {clean}", item.name));
                    let mut live = self.live.write().await;
                    live.last_error = Some(clean);
                }
                Err(err) if is_transient_error(&err) => {
                    consecutive_transient += 1;
                    self.config
                        .add_log("WARN", format!("Temporary pause on {}: {err}", item.name));
                    let mut live = self.live.write().await;
                    live.last_error = Some(err);
                    if consecutive_transient >= 3 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                Err(err) => {
                    consecutive_transient = 0;
                    self.config
                        .add_log("ERROR", format!("Backup failed for {}: {err}", item.name));
                    {
                        let mut st = self.config.backup_state.write().unwrap();
                        if !st.failed_keys.contains(&key) {
                            st.failed_keys.push(key);
                        }
                        st.push_record(BackupRecord {
                            name: item.name.clone(),
                            kind: item.kind.clone(),
                            size: item.size,
                            status: "err".to_string(),
                            message: err.clone(),
                            timestamp: now_secs(),
                        });
                    }
                    let _ = self.config.save_backup_state();
                    let mut live = self.live.write().await;
                    live.last_error = Some(err);
                }
            }
            {
                let mut live = self.live.write().await;
                live.queue_done_in_run = idx + 1;
            }
        }

        self.invalidate_pending_cache().await;
        let final_cfg = self.config.get_config();
        let mut live = self.live.write().await;
        live.running = false;
        live.current_file = None;
        live.queue_done_in_run = total;
        live.state_label = "Sync complete".to_string();
        if final_cfg.backup_enabled {
            android_bridge::set_backup_service_state(
                true,
                "Auto-Backup active • Up to date",
                final_cfg.backup_interval_mins,
                &final_cfg.upload_network,
                final_cfg.silent_background,
            );
        }
    }
}

fn check_network_blocked(cfg: &crate::config::AppConfig, net_type: &str) -> Option<&'static str> {
    if net_type == "none" {
        return Some("Waiting for internet connection");
    }
    let mode = if !cfg.upload_network.is_empty() {
        cfg.upload_network.as_str()
    } else if cfg.backup_wifi_only {
        "wifi_only"
    } else {
        "wifi_and_mobile"
    };
    match mode {
        "wifi_only" if net_type != "wifi" => Some("Waiting for Wi-Fi"),
        "mobile_only" if net_type != "mobile" => Some("Waiting for Mobile Data"),
        _ => None,
    }
}

fn normalize_slash_lower(s: &str) -> String {
    s.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn parent_dir_raw(path: &str) -> String {
    let trimmed = path.trim();
    match trimmed.rfind(|c| c == '/' || c == '\\') {
        Some(idx) if idx > 0 => trimmed[..idx].to_string(),
        _ => trimmed.to_string(),
    }
}

fn parent_dir_lower(path: &str) -> String {
    let norm = normalize_slash_lower(path);
    match norm.rfind('/') {
        Some(idx) if idx > 0 => norm[..idx].to_string(),
        _ => norm,
    }
}

fn folder_rule_matches(bucket_lc: &str, dir_lc: &str, raw_rule: &str) -> bool {
    let mut rule = normalize_slash_lower(raw_rule);
    if rule.is_empty() {
        return false;
    }
    let wildcard_sub = if let Some(stripped) = rule.strip_suffix("/*") {
        rule = stripped.trim_end_matches('/').to_string();
        true
    } else {
        false
    };
    if rule.is_empty() {
        return false;
    }
    if rule.contains('/') {
        let exact_or_suffix = dir_lc == rule || dir_lc.ends_with(&format!("/{rule}"));
        if wildcard_sub {
            exact_or_suffix || dir_lc.starts_with(&format!("{rule}/"))
        } else {
            exact_or_suffix
        }
    } else {
        bucket_lc == rule
            || bucket_lc.contains(&rule)
            || dir_lc.split('/').any(|seg| seg == rule || seg.contains(&rule))
    }
}

pub fn is_item_folder_included(
    cfg: &crate::config::AppConfig,
    bucket: &str,
    path: &str,
) -> bool {
    let b_lower = bucket.to_ascii_lowercase();
    let d_lower = parent_dir_lower(path);
    if b_lower.contains("televault")
        || d_lower == "televault"
        || d_lower.contains("/televault")
    {
        return false;
    }
    if cfg
        .excluded_folders
        .iter()
        .any(|r| folder_rule_matches(&b_lower, &d_lower, r))
    {
        return false;
    }
    let mode = if cfg.backup_folder_mode.trim().is_empty() {
        if cfg.backup_folders.is_empty() {
            "all_except_excluded"
        } else {
            "only_selected"
        }
    } else {
        cfg.backup_folder_mode.trim()
    };
    if mode == "only_selected" {
        if cfg.backup_folders.iter().all(|s| s.trim().is_empty()) {
            return false;
        }
        return cfg
            .backup_folders
            .iter()
            .any(|r| folder_rule_matches(&b_lower, &d_lower, r));
    }
    true
}

pub fn scan_media_for_config(
    cfg: &crate::config::AppConfig,
) -> Result<Vec<android_bridge::DeviceMediaItem>, String> {
    let mut items = android_bridge::scan_device_media_extended(
        cfg.backup_photos,
        cfg.backup_videos,
        cfg.backup_audio,
        cfg.backup_docs,
    )?;
    #[cfg(not(target_os = "android"))]
    {
        let mut extra_dirs: Vec<String> = Vec::new();
        for raw in cfg.backup_folders.iter().chain(cfg.excluded_folders.iter()) {
            let trimmed = raw
                .trim()
                .trim_end_matches("/*")
                .trim_end_matches("\\*")
                .trim();
            if !trimmed.is_empty() && Path::new(trimmed).is_absolute() {
                extra_dirs.push(trimmed.to_string());
            }
        }
        if !extra_dirs.is_empty() {
            android_bridge::scan_win_extra_dirs(
                &extra_dirs,
                cfg.backup_photos,
                cfg.backup_videos,
                cfg.backup_audio,
                cfg.backup_docs,
                &mut items,
            );
        }
    }
    Ok(items)
}

pub fn list_device_folder_stats(
    cfg: &crate::config::AppConfig,
) -> Result<Vec<DeviceFolderStat>, String> {
    let items = scan_media_for_config(cfg)?;
    let mut map: HashMap<String, DeviceFolderStat> = HashMap::new();
    for item in items {
        let b_lower = item.bucket.to_ascii_lowercase();
        let d_lower = parent_dir_lower(&item.path);
        if b_lower.contains("televault")
            || d_lower == "televault"
            || d_lower.contains("/televault")
        {
            continue;
        }
        let dir_display = parent_dir_raw(&item.path);
        let fallback_name = Path::new(&dir_display)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Folder")
            .to_string();
        let bucket_name = if item.bucket.trim().is_empty() {
            fallback_name
        } else {
            item.bucket.clone()
        };
        let included = is_item_folder_included(cfg, &bucket_name, &item.path);
        let entry = map.entry(d_lower).or_insert_with(|| DeviceFolderStat {
            name: bucket_name,
            folder_path: dir_display,
            sample_path: item.path.clone(),
            count: 0,
            total_bytes: 0,
            photos: 0,
            videos: 0,
            other: 0,
            included,
        });
        entry.count += 1;
        entry.total_bytes = entry.total_bytes.saturating_add(item.size);
        match item.kind.as_str() {
            "photo" => entry.photos += 1,
            "video" => entry.videos += 1,
            _ => entry.other += 1,
        }
    }
    let mut out: Vec<DeviceFolderStat> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then(b.total_bytes.cmp(&a.total_bytes))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    Ok(out)
}

fn filter_pending_items(
    cfg: &crate::config::AppConfig,
    st: &crate::config::BackupState,
    items: Vec<android_bridge::DeviceMediaItem>,
) -> Vec<android_bridge::DeviceMediaItem> {
    items
        .into_iter()
        .filter(|item| {
            if item.size == 0 || (!cfg.auto_split_backup && item.size > 1_950_000_000) {
                return false;
            }
            if !is_item_folder_included(cfg, &item.bucket, &item.path) {
                return false;
            }
            let key = dedup_key(&item.name, item.size, item.date_modified);
            !st.uploaded_keys.contains(&key) && !st.failed_keys.contains(&key)
        })
        .collect()
}

fn is_transient_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("429")
        || lower.contains("too many requests")
        || lower.contains("flood_wait")
        || lower.contains("request error")
        || lower.contains("timed out")
        || lower.contains("connection")
        || lower.contains("unreachable")
}

pub fn dedup_key(name: &str, size: u64, mtime: i64) -> String {
    format!("{size}:{name}:{mtime}")
}

async fn upload_single_item(
    tg: &TelegramManager,
    cfg: &crate::config::AppConfig,
    path: &Path,
    item: &android_bridge::DeviceMediaItem,
    local_online_once: Option<bool>,
) -> Result<String, String> {
    match cfg.upload_provider.as_str() {
        "bot_api" => {
            upload_via_bot_api(
                cfg,
                cfg.backup_chat_id,
                path,
                &item.name,
                &item.mime,
                &item.kind,
                local_online_once,
            )
            .await
        }
        "custom_api" => upload_to_custom_api(cfg, path, &item.name, &item.mime).await,
        _ => {
            let chat_id = cfg
                .backup_chat_id
                .ok_or_else(|| "No backup channel selected".to_string())?;
            tg.upload_file_to_channel(
                chat_id,
                path,
                &item.name,
                &item.mime,
                &item.kind,
                item.width,
                item.height,
                item.duration_ms,
                &cfg.upload_mode,
            )
            .await
            .map(|msg_id| format!("Backed up (msg #{msg_id})"))
        }
    }
}

async fn upload_split_item(
    tg: &TelegramManager,
    cfg: &crate::config::AppConfig,
    cache_dir: &Path,
    src_path: &Path,
    name: &str,
    _mime: &str,
    total_size: u64,
    split_bytes: u64,
    local_online_once: Option<bool>,
) -> Result<String, String> {
    let total_parts = ((total_size + split_bytes - 1) / split_bytes) as usize;
    let mut offset = 0u64;
    for idx in 0..total_parts {
        let chunk_len = (total_size - offset).min(split_bytes);
        let part_name = format!("{name}.part{:03}", idx + 1);
        let part_path = cache_dir.join(format!("bksplit_{}_{}", now_secs(), part_name));
        let src = src_path.to_path_buf();
        let dst = part_path.clone();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            use std::io::{Read, Seek, Write};
            let mut in_f = std::fs::File::open(&src).map_err(|e| format!("{e}"))?;
            in_f.seek(std::io::SeekFrom::Start(offset))
                .map_err(|e| format!("{e}"))?;
            let mut out_f = std::fs::File::create(&dst).map_err(|e| format!("{e}"))?;
            let mut rem = chunk_len;
            let mut buf = vec![0u8; 256 * 1024];
            while rem > 0 {
                let want = (rem as usize).min(buf.len());
                let n = in_f.read(&mut buf[..want]).map_err(|e| format!("{e}"))?;
                if n == 0 {
                    break;
                }
                out_f.write_all(&buf[..n]).map_err(|e| format!("{e}"))?;
                rem -= n as u64;
            }
            out_f.flush().map_err(|e| format!("{e}"))?;
            Ok(())
        })
        .await
        .map_err(|e| format!("{e}"))??;

        let part_item = android_bridge::DeviceMediaItem {
            id: 0,
            path: part_path.to_string_lossy().to_string(),
            name: part_name.clone(),
            mime: "application/octet-stream".to_string(),
            size: chunk_len,
            date_modified: 0,
            kind: "file".to_string(),
            bucket: String::new(),
            width: 0,
            height: 0,
            duration_ms: 0,
        };
        let mut split_cfg = cfg.clone();
        split_cfg.upload_mode = "original".to_string();
        let up_res = upload_single_item(tg, &split_cfg, &part_path, &part_item, local_online_once).await;
        let _ = tokio::fs::remove_file(&part_path).await;
        up_res?;
        offset += chunk_len;
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    Ok(format!("Split backup uploaded ({total_parts} parts)"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn folder_include_exclude_rules() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.backup_folder_mode, "all_except_excluded");

        assert!(is_item_folder_included(&cfg, "Camera", "/storage/emulated/0/DCIM/Camera/a.jpg"));
        assert!(!is_item_folder_included(&cfg, "TeleVault", "/storage/emulated/0/Pictures/TeleVault/a.jpg"));
        assert!(!is_item_folder_included(&cfg, "TeleVault", "C:\\Users\\T\\Pictures\\TeleVault\\a.jpg"));

        cfg.excluded_folders = vec!["/storage/emulated/0/Pictures/Screenshots".to_string(), "WhatsApp".to_string()];
        assert!(is_item_folder_included(&cfg, "Camera", "/storage/emulated/0/DCIM/Camera/a.jpg"));
        assert!(!is_item_folder_included(&cfg, "Screenshots", "/storage/emulated/0/Pictures/Screenshots/s.png"));
        assert!(is_item_folder_included(&cfg, "Pictures", "/storage/emulated/0/Pictures/p.jpg"));
        assert!(!is_item_folder_included(&cfg, "WhatsApp Images", "/storage/emulated/0/Android/media/WhatsApp Images/w.jpg"));

        cfg.backup_folder_mode = "only_selected".to_string();
        cfg.backup_folders = vec!["/storage/emulated/0/DCIM/Camera".to_string(), "D:\\Wedding\\*".to_string()];
        cfg.excluded_folders = vec!["D:\\Wedding\\Outtakes".to_string()];
        assert!(is_item_folder_included(&cfg, "Camera", "/storage/emulated/0/DCIM/Camera/a.jpg"));
        assert!(!is_item_folder_included(&cfg, "Download", "/storage/emulated/0/Download/b.jpg"));
        assert!(is_item_folder_included(&cfg, "Ceremony", "D:\\Wedding\\Ceremony\\01.jpg"));
        assert!(!is_item_folder_included(&cfg, "Outtakes", "D:\\Wedding\\Outtakes\\bad.jpg"));
    }
}
