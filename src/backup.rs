use crate::platform as android_bridge;
use crate::config::{now_secs, BackupRecord, ConfigStore};
use crate::localsend::{
    is_local_bot_server_reachable, upload_to_custom_api, upload_via_bot_api,
};
use crate::telegram::{ManifestScanEntry, TelegramManager};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify, RwLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupFileReceipt {
    pub v: u32,
    pub app: String,
    pub dedup_key: String,
    pub quick_hash: String,
    pub name: String,
    pub size: u64,
    pub date_modified: i64,
    pub kind: String,
    pub mime: String,
    pub folder: String,
    pub device: String,
    pub target_msg_id: Option<i32>,
    pub provider: String,
    pub parts: usize,
    pub uploaded_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupChannelManifest {
    pub v: u32,
    pub app: String,
    pub kind: String, // "channel_manifest"
    pub chat_id: i64,
    pub chat_title: String,
    pub generated_at: u64,
    pub newest_msg_id: i32,
    pub counts_by_kind: HashMap<String, usize>,
    pub total_entries: usize,
    pub entries: Vec<ManifestScanEntry>,
}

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
    pub remote_receipts_count: u64,
    pub remote_syncing: bool,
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
    remote_syncing: bool,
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

    pub fn sync_log_warn(&self, msg: String) {
        self.config.add_log("WARN", msg);
    }

    pub fn trigger_scan(&self) {
        self.notify.notify_one();
    }

    /// Ensures MTProto login immediately powers Auto-Backup without needing Bot/Local Server
    /// credentials first. Other upload providers stay optional until configured.
    pub async fn ensure_mtproto_backup_ready(&self, auto_enable: bool) -> bool {
        if !self.tg.session.has_auth_key() {
            return false;
        }
        let mut cfg = self.config.get_config();
        let has_bot = cfg.upload_provider == "bot_api" && has_bot_credentials(&cfg);
        let has_custom =
            cfg.upload_provider == "custom_api" && !cfg.custom_upload_url.trim().is_empty();
        let mut changed = false;

        if !has_bot && !has_custom && cfg.upload_provider != "mtproto" {
            cfg.upload_provider = "mtproto".to_string();
            changed = true;
        }

        if cfg.upload_provider == "mtproto" && cfg.backup_chat_id.is_none() {
            let resolved = if !cfg.bot_chat_id.trim().is_empty() {
                if let Ok(id) = self.tg.resolve_chat_target_id(&cfg.bot_chat_id).await {
                    Some((id, cfg.bot_chat_id.trim().to_string()))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((pid, title)) = resolved {
                cfg.backup_chat_id = Some(pid);
                cfg.backup_chat_title = title;
                changed = true;
            } else if let Ok(saved_id) = self.tg.get_saved_peer_id().await {
                cfg.backup_chat_id = Some(saved_id);
                cfg.backup_chat_title = "Saved Messages".to_string();
                changed = true;
            }
        }

        if auto_enable && !cfg.backup_enabled && !cfg.backup_user_paused {
            if (cfg.upload_provider == "mtproto" && cfg.backup_chat_id.is_some())
                || has_bot
                || has_custom
            {
                cfg.backup_enabled = true;
                changed = true;
            }
        }

        if changed {
            let _ = self.config.save_config(cfg.clone());
            self.invalidate_pending_cache().await;
            self.config.add_log(
                "INFO",
                format!(
                    "MTProto backup ready (provider={}, target={})",
                    cfg.upload_provider,
                    if cfg.backup_chat_title.is_empty() {
                        "Saved Messages"
                    } else {
                        &cfg.backup_chat_title
                    }
                ),
            );
            android_bridge::set_backup_service_state(
                cfg.backup_enabled,
                if cfg.backup_enabled {
                    "MTProto Auto-Backup active"
                } else {
                    "Auto-Backup paused"
                },
                cfg.backup_interval_mins,
                &cfg.upload_network,
                cfg.silent_background,
            );
            if cfg.backup_enabled {
                self.trigger_scan();
            }
        }
        changed
    }

    pub fn start_background_loop(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            {
                let cur = engine.config.get_config();
                let unconfigured_fresh = !cur.backup_enabled
                    && !cur.backup_user_paused
                    && cur.backup_chat_id.is_none()
                    && !has_bot_credentials(&cur);
                engine.ensure_mtproto_backup_ready(unconfigured_fresh).await;
            }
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
            remote_receipts_count: st
                .remote_receipts_count
                .max(st.uploaded_hashes.len() as u64)
                .max(st.uploaded_loose_keys.len() as u64),
            remote_syncing: live.remote_syncing,
            recent: st.recent.into_iter().collect(),
        }
    }

    async fn resolve_peer_async(&self, cfg: &crate::config::AppConfig) -> Option<i64> {
        if let Some(id) = resolve_backup_peer_id(cfg) {
            return Some(id);
        }
        if cfg.upload_provider == "bot_api" && !cfg.bot_chat_id.trim().is_empty() {
            if let Ok(id) = self.tg.resolve_chat_target_id(&cfg.bot_chat_id).await {
                return Some(id);
            }
        }
        None
    }

    pub async fn build_and_upload_channel_manifest(&self) -> Result<(usize, usize, String), String> {
        let _guard = self.run_lock.lock().await;
        let cfg = self.config.get_config();
        let Some(peer_id) = self.resolve_peer_async(&cfg).await else {
            return Err("No backup channel selected (set Backup Channel or -100... ID first)".to_string());
        };
        if !self.tg.session.has_auth_key() {
            return Err("Telegram account must be signed in to scan channel history".to_string());
        }

        {
            let mut live = self.live.write().await;
            live.running = true;
            live.remote_syncing = true;
            live.queue_total = 0;
            live.queue_done_in_run = 0;
            live.current_file = None;
            live.last_error = None;
            live.state_label = "Scanning channel history (images, videos, docs, files)...".to_string();
        }

        let scanned_cnt = Arc::new(AtomicUsize::new(0));
        let found_cnt = Arc::new(AtomicUsize::new(0));
        let done_flag = Arc::new(AtomicBool::new(false));

        let ticker_live = Arc::new(tokio::sync::Notify::new());
        let sc_t = Arc::clone(&scanned_cnt);
        let fd_t = Arc::clone(&found_cnt);
        let df_t = Arc::clone(&done_flag);
        let live_state_ref = &self.live;
        let _ = ticker_live;

        // Run scan concurrently with lightweight progress label updater using tokio::select!
        let sc_cb = Arc::clone(&scanned_cnt);
        let fd_cb = Arc::clone(&found_cnt);
        let scan_fut = self.tg.scan_all_channel_entries_for_manifest(peer_id, move |s, f| {
            sc_cb.store(s, Ordering::Relaxed);
            fd_cb.store(f, Ordering::Relaxed);
        });
        tokio::pin!(scan_fut);

        let scan_res = loop {
            tokio::select! {
                res = &mut scan_fut => break res,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    let s = sc_t.load(Ordering::Relaxed);
                    let f = fd_t.load(Ordering::Relaxed);
                    if s > 0 {
                        let mut live = live_state_ref.write().await;
                        live.state_label = format!("Scanning channel: {s} msgs • {f} files found...");
                    }
                }
            }
        };
        done_flag.store(true, Ordering::Relaxed);
        let _ = df_t;

        let scan = match scan_res {
            Ok(v) => v,
            Err(err) => {
                let mut live = self.live.write().await;
                live.running = false;
                live.remote_syncing = false;
                live.last_error = Some(err.clone());
                live.state_label = "Channel scan failed".to_string();
                return Err(err);
            }
        };

        // Deduplicate named entries cleanly (keeping newest msg_id) while preserving every unique file
        let mut seen_loose: HashSet<String> = HashSet::new();
        let mut deduped: Vec<ManifestScanEntry> = Vec::with_capacity(scan.entries.len());
        let mut counts_by_kind: HashMap<String, usize> = HashMap::new();

        for ent in scan.entries {
            if !ent.loose_key.is_empty() && !seen_loose.insert(ent.loose_key.clone()) {
                continue;
            }
            *counts_by_kind.entry(ent.kind.clone()).or_insert(0) += 1;
            deduped.push(ent);
        }

        let total_entries = deduped.len();
        let chat_title = if !cfg.backup_chat_title.trim().is_empty() {
            cfg.backup_chat_title.clone()
        } else if !cfg.bot_chat_id.trim().is_empty() {
            cfg.bot_chat_id.clone()
        } else {
            format!("Channel {peer_id}")
        };

        let manifest = BackupChannelManifest {
            v: 2,
            app: "televault".to_string(),
            kind: "channel_manifest".to_string(),
            chat_id: peer_id,
            chat_title: chat_title.clone(),
            generated_at: now_secs(),
            newest_msg_id: scan.newest_msg_id,
            counts_by_kind: counts_by_kind.clone(),
            total_entries,
            entries: deduped.clone(),
        };

        let json_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("{e}"))?;
        let manifest_name = format!("TeleVault_Channel_Manifest_{peer_id}.tvbackup.json");
        let tmp_path = self
            .config
            .paths
            .file_cache_dir
            .join(format!("manifest_{peer_id}_{}.tvbackup.json", now_secs()));
        tokio::fs::write(&tmp_path, &json_bytes)
            .await
            .map_err(|e| format!("Failed writing manifest JSON: {e}"))?;

        {
            let mut live = self.live.write().await;
            live.state_label = format!("Uploading {manifest_name} ({total_entries} files)...");
        }

        let caption = format!(
            "TeleVault Channel Backup Manifest ({total_entries} files across {} msgs indexed for cross-device resume)",
            scan.scanned_messages
        );

        let upload_res: Result<Option<i32>, String> = if cfg.upload_provider == "mtproto" {
            self.tg
                .upload_file_with_caption(
                    peer_id,
                    &tmp_path,
                    &manifest_name,
                    "application/json",
                    &caption,
                    false,
                )
                .await
                .map(Some)
        } else {
            match upload_receipt_sidecar(&self.tg, &cfg, &tmp_path, &manifest_name, None).await {
                Ok(mid) => Ok(mid),
                Err(bot_err) => {
                    self.config
                        .add_log("WARN", format!("Manifest Bot API fallback to MTProto: {bot_err}"));
                    self.tg
                        .upload_file_with_caption(
                            peer_id,
                            &tmp_path,
                            &manifest_name,
                            "application/json",
                            &caption,
                            false,
                        )
                        .await
                        .map(Some)
                }
            }
        };
        let _ = tokio::fs::remove_file(&tmp_path).await;

        let uploaded_mid = match upload_res {
            Ok(mid) => mid,
            Err(err) => {
                let mut live = self.live.write().await;
                live.running = false;
                live.remote_syncing = false;
                live.last_error = Some(err.clone());
                live.state_label = "Manifest upload failed".to_string();
                return Err(err);
            }
        };

        {
            let mut st = self.config.backup_state.write().unwrap();
            let mut newly_added_bytes = 0u64;
            for ent in &deduped {
                if !ent.loose_key.is_empty() && st.uploaded_loose_keys.insert(ent.loose_key.clone()) {
                    newly_added_bytes = newly_added_bytes.saturating_add(ent.size);
                }
            }
            st.total_uploaded_bytes = st.total_uploaded_bytes.saturating_add(newly_added_bytes);
            let max_mid = uploaded_mid.unwrap_or(scan.newest_msg_id).max(scan.newest_msg_id);
            if max_mid > 0 {
                let prev = st.remote_synced_msg_ids.get(&peer_id).copied().unwrap_or(0);
                if max_mid > prev {
                    st.remote_synced_msg_ids.insert(peer_id, max_mid);
                }
            }
            st.remote_receipts_count = st
                .remote_receipts_count
                .max(st.uploaded_loose_keys.len() as u64)
                .max(st.uploaded_hashes.len() as u64);
            st.total_uploaded_count = st
                .total_uploaded_count
                .max(st.uploaded_keys.len().max(st.uploaded_loose_keys.len()) as u64);
            st.push_record(BackupRecord {
                name: manifest_name.clone(),
                kind: "file".to_string(),
                size: json_bytes.len() as u64,
                status: "ok".to_string(),
                message: format!(
                    "Indexed {total_entries} channel files into 1 JSON{}",
                    uploaded_mid.map(|id| format!(" (msg #{id})")).unwrap_or_default()
                ),
                timestamp: now_secs(),
            });
        }
        let _ = self.config.save_backup_state();
        self.invalidate_pending_cache().await;

        self.config.add_log(
            "INFO",
            format!(
                "Uploaded 1-time channel manifest '{manifest_name}': {total_entries} files from {} msgs",
                scan.scanned_messages
            ),
        );

        {
            let mut live = self.live.write().await;
            live.running = false;
            live.remote_syncing = false;
            live.last_scan_ts = now_secs();
            live.state_label = format!("Indexed {total_entries} files -> 1 JSON");
        }

        Ok((scan.scanned_messages, total_entries, manifest_name))
    }

    pub async fn sync_remote_receipts(&self, force_full: bool) -> Result<(usize, usize), String> {
        let cfg = self.config.get_config();
        self.sync_remote_receipts_for_cfg(&cfg, force_full).await
    }

    async fn sync_remote_receipts_for_cfg(
        &self,
        cfg: &crate::config::AppConfig,
        force_full: bool,
    ) -> Result<(usize, usize), String> {
        let Some(peer_id) = self.resolve_peer_async(cfg).await else {
            return Err("No backup channel selected".to_string());
        };
        if !self.tg.session.has_auth_key() {
            return Err("Telegram account not signed in for cloud receipt sync".to_string());
        }

        let min_msg_id = if force_full {
            0
        } else {
            self.config
                .backup_state
                .read()
                .unwrap()
                .remote_synced_msg_ids
                .get(&peer_id)
                .copied()
                .unwrap_or(0)
        };

        {
            let mut live = self.live.write().await;
            live.remote_syncing = true;
        }
        let scan_res = self
            .tg
            .scan_backup_receipt_files(peer_id, min_msg_id, &self.config.paths.file_cache_dir)
            .await;
        {
            let mut live = self.live.write().await;
            live.remote_syncing = false;
        }
        let scan = scan_res?;

        let mut imported = 0usize;
        let receipt_count = scan.receipts.len();
        {
            let mut st = self.config.backup_state.write().unwrap();
            for val in scan.receipts {
                if val.get("kind").and_then(|v| v.as_str()) == Some("channel_manifest") {
                    if let Ok(manifest) = serde_json::from_value::<BackupChannelManifest>(val) {
                        for ent in manifest.entries {
                            if !ent.loose_key.trim().is_empty()
                                && st.uploaded_loose_keys.insert(ent.loose_key.clone())
                            {
                                imported += 1;
                                st.total_uploaded_bytes =
                                    st.total_uploaded_bytes.saturating_add(ent.size);
                            }
                        }
                    }
                    continue;
                }
                let Ok(rec) = serde_json::from_value::<BackupFileReceipt>(val) else {
                    continue;
                };
                let mut is_new = false;
                if !rec.dedup_key.trim().is_empty() && st.uploaded_keys.insert(rec.dedup_key.clone()) {
                    is_new = true;
                }
                if !rec.quick_hash.trim().is_empty() && st.uploaded_hashes.insert(rec.quick_hash.clone()) {
                    is_new = true;
                }
                if !rec.name.trim().is_empty() && rec.size > 0 {
                    st.uploaded_loose_keys
                        .insert(loose_key(&rec.name, rec.size));
                }
                if is_new {
                    imported += 1;
                    st.total_uploaded_bytes = st.total_uploaded_bytes.saturating_add(rec.size);
                    if st.recent.len() < 40 {
                        st.push_record(BackupRecord {
                            name: rec.name.clone(),
                            kind: rec.kind.clone(),
                            size: rec.size,
                            status: "ok".to_string(),
                            message: format!(
                                "Cloud synced ({})",
                                if rec.device.is_empty() { "Telegram" } else { &rec.device }
                            ),
                            timestamp: rec.uploaded_at,
                        });
                    }
                }
            }
            if scan.newest_msg_id > 0 {
                let prev = st.remote_synced_msg_ids.get(&peer_id).copied().unwrap_or(0);
                if scan.newest_msg_id > prev {
                    st.remote_synced_msg_ids.insert(peer_id, scan.newest_msg_id);
                }
            }
            st.remote_receipts_count = st
                .remote_receipts_count
                .max(st.uploaded_hashes.len() as u64)
                .max(st.uploaded_loose_keys.len() as u64);
            st.total_uploaded_count = st
                .total_uploaded_count
                .max(st.uploaded_keys.len().max(st.uploaded_loose_keys.len()) as u64);
        }
        let _ = self.config.save_backup_state();
        self.invalidate_pending_cache().await;
        if imported > 0 {
            self.config.add_log(
                "INFO",
                format!(
                    "Synced {imported} cloud backup receipt(s) ({receipt_count} JSON(s) from peer {peer_id})"
                ),
            );
        }
        Ok((scan.scanned_messages, imported))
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

        let mut cfg = self.config.get_config();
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

        if self.tg.session.has_auth_key() {
            let missing_optional_creds = (cfg.upload_provider == "bot_api"
                && !has_bot_credentials(&cfg))
                || (cfg.upload_provider == "custom_api"
                    && cfg.custom_upload_url.trim().is_empty())
                || (cfg.upload_provider == "mtproto" && cfg.backup_chat_id.is_none());
            if missing_optional_creds {
                self.ensure_mtproto_backup_ready(false).await;
                cfg = self.config.get_config();
            }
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
            live.state_label = "Checking cloud JSON receipts...".to_string();
            live.last_error = None;
        }

        if self.tg.session.has_auth_key() && resolve_backup_peer_id(&cfg).is_some() {
            if let Err(err) = self.sync_remote_receipts_for_cfg(&cfg, false).await {
                self.config
                    .add_log("WARN", format!("Cloud receipt pre-sync skipped: {err}"));
            }
        }

        {
            let mut live = self.live.write().await;
            live.state_label = "Scanning phone media...".to_string();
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
            let qh_opt = if res.is_ok() {
                let p_buf = path.to_path_buf();
                let sz = item.size;
                tokio::task::spawn_blocking(move || compute_quick_hash(&p_buf, sz))
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            match res {
                Ok((msg, target_msg_id, parts)) => {
                    consecutive_transient = 0;
                    {
                        let mut st = self.config.backup_state.write().unwrap();
                        st.uploaded_keys.insert(key.clone());
                        if let Some(ref qh) = qh_opt {
                            st.uploaded_hashes.insert(qh.clone());
                        }
                        st.total_uploaded_count += 1;
                        st.total_uploaded_bytes += item.size;
                        st.push_record(BackupRecord {
                            name: item.name.clone(),
                            kind: item.kind.clone(),
                            size: item.size,
                            status: "ok".to_string(),
                            message: msg.clone(),
                            timestamp: now_secs(),
                        });
                    }
                    let _ = self.config.save_backup_state();

                    // Upload matching per-file *.tvbackup.json receipt alongside the file
                    if latest_cfg.upload_json_receipts {
                        let receipt = BackupFileReceipt {
                            v: 1,
                            app: "televault".to_string(),
                            dedup_key: key.clone(),
                            quick_hash: qh_opt.clone().unwrap_or_default(),
                            name: item.name.clone(),
                            size: item.size,
                            date_modified: item.date_modified,
                            kind: item.kind.clone(),
                            mime: item.mime.clone(),
                            folder: item.bucket.clone(),
                            device: self.config.device_model.clone(),
                            target_msg_id,
                            provider: latest_cfg.upload_provider.clone(),
                            parts,
                            uploaded_at: now_secs(),
                        };
                        if let Ok(json_bytes) = serde_json::to_vec_pretty(&receipt) {
                            let rcpt_tmp = self.config.paths.file_cache_dir.join(format!(
                                "rcpt_{}_{}.tvbackup.json",
                                now_secs(),
                                idx
                            ));
                            if tokio::fs::write(&rcpt_tmp, &json_bytes).await.is_ok() {
                                let rcpt_name = format!("{}.tvbackup.json", item.name);
                                match upload_receipt_sidecar(
                                    &self.tg,
                                    &latest_cfg,
                                    &rcpt_tmp,
                                    &rcpt_name,
                                    local_online_once,
                                )
                                .await
                                {
                                    Ok(rcpt_msg_id) => {
                                        let mut st = self.config.backup_state.write().unwrap();
                                        st.remote_receipts_count = st.remote_receipts_count.saturating_add(1);
                                        if let (Some(pid), Some(mid)) = (resolve_backup_peer_id(&latest_cfg), rcpt_msg_id) {
                                            let prev = st.remote_synced_msg_ids.get(&pid).copied().unwrap_or(0);
                                            if mid > prev {
                                                st.remote_synced_msg_ids.insert(pid, mid);
                                            }
                                        }
                                        drop(st);
                                        let _ = self.config.save_backup_state();
                                    }
                                    Err(re) => {
                                        self.config.add_log(
                                            "WARN",
                                            format!("Uploaded {}, JSON receipt warning: {re}", item.name),
                                        );
                                    }
                                }
                                let _ = tokio::fs::remove_file(&rcpt_tmp).await;
                            }
                        }
                    }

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
            if st.uploaded_keys.contains(&key) || st.failed_keys.contains(&key) {
                return false;
            }
            if !st.uploaded_loose_keys.is_empty()
                && st
                    .uploaded_loose_keys
                    .contains(&loose_key(&item.name, item.size))
            {
                return false;
            }
            if !st.uploaded_hashes.is_empty() {
                if let Some(qh) = compute_quick_hash(Path::new(&item.path), item.size) {
                    if st.uploaded_hashes.contains(&qh) {
                        return false;
                    }
                }
            }
            true
        })
        .collect()
}

pub fn loose_key(name: &str, size: u64) -> String {
    format!("{size}:{}", name.trim().to_ascii_lowercase())
}

pub fn has_bot_credentials(cfg: &crate::config::AppConfig) -> bool {
    let has_tok = !cfg.bot_token.trim().is_empty() || !cfg.cloud_bot_token.trim().is_empty();
    let has_chat = !cfg.bot_chat_id.trim().is_empty() || cfg.backup_chat_id.is_some();
    has_tok && has_chat
}

pub fn resolve_backup_peer_id(cfg: &crate::config::AppConfig) -> Option<i64> {
    if cfg.upload_provider == "bot_api" {
        if let Ok(id) = cfg.bot_chat_id.trim().parse::<i64>() {
            return Some(id);
        }
    }
    cfg.backup_chat_id
}

pub fn compute_quick_hash(path: &Path, expected_size: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let actual_size = f.metadata().ok().map(|m| m.len()).unwrap_or(expected_size);
    if actual_size == 0 {
        return None;
    }
    let chunk_cap = 65_536usize;
    let mut hasher = Sha256::new();
    hasher.update(actual_size.to_le_bytes());

    let mut head = vec![0u8; chunk_cap.min(actual_size as usize)];
    if f.read_exact(&mut head).is_ok() {
        hasher.update(&head);
    }
    if actual_size > chunk_cap as u64 {
        let tail_start = actual_size - chunk_cap as u64;
        if f.seek(SeekFrom::Start(tail_start)).is_ok() {
            let mut tail = vec![0u8; chunk_cap];
            if f.read_exact(&mut tail).is_ok() {
                hasher.update(&tail);
            }
        }
    }
    let digest = hex::encode(hasher.finalize());
    Some(format!("{actual_size}:{}", &digest[..32]))
}

fn extract_msg_id(summary: &str) -> Option<i32> {
    let marker = "msg #";
    let idx = summary.find(marker)?;
    let rest = &summary[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i32>().ok()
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
) -> Result<(String, Option<i32>, usize), String> {
    match cfg.upload_provider.as_str() {
        "bot_api" => {
            let s = upload_via_bot_api(
                cfg,
                cfg.backup_chat_id,
                path,
                &item.name,
                &item.mime,
                &item.kind,
                local_online_once,
            )
            .await?;
            let mid = extract_msg_id(&s);
            Ok((s, mid, 1))
        }
        "custom_api" => {
            let s = upload_to_custom_api(cfg, path, &item.name, &item.mime).await?;
            Ok((s, None, 1))
        }
        _ => {
            let chat_id = cfg
                .backup_chat_id
                .ok_or_else(|| "No backup channel selected".to_string())?;
            let msg_id = tg
                .upload_file_to_channel(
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
                .await?;
            Ok((format!("Backed up (msg #{msg_id})"), Some(msg_id), 1))
        }
    }
}

async fn upload_receipt_sidecar(
    tg: &TelegramManager,
    cfg: &crate::config::AppConfig,
    path: &Path,
    receipt_name: &str,
    local_online_once: Option<bool>,
) -> Result<Option<i32>, String> {
    let mut doc_cfg = cfg.clone();
    doc_cfg.upload_mode = "original".to_string();
    match doc_cfg.upload_provider.as_str() {
        "bot_api" => {
            let s = upload_via_bot_api(
                &doc_cfg,
                doc_cfg.backup_chat_id,
                path,
                receipt_name,
                "application/json",
                "file",
                local_online_once,
            )
            .await?;
            Ok(extract_msg_id(&s))
        }
        "custom_api" => {
            let _ = upload_to_custom_api(&doc_cfg, path, receipt_name, "application/json").await?;
            Ok(None)
        }
        _ => {
            let chat_id = doc_cfg
                .backup_chat_id
                .ok_or_else(|| "No backup channel selected".to_string())?;
            let mid = tg
                .upload_file_to_channel(
                    chat_id,
                    path,
                    receipt_name,
                    "application/json",
                    "file",
                    0,
                    0,
                    0,
                    "original",
                )
                .await?;
            Ok(Some(mid))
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
) -> Result<(String, Option<i32>, usize), String> {
    let total_parts = ((total_size + split_bytes - 1) / split_bytes) as usize;
    let mut offset = 0u64;
    let mut first_msg_id: Option<i32> = None;
    for idx in 0..total_parts {
        let chunk_len = (total_size - offset).min(split_bytes);
        let part_name = format!("{name}.part{:03}", idx + 1);
        let part_path = cache_dir.join(format!("bksplit_{}_{}", now_secs(), part_name));
        let src = src_path.to_path_buf();
        let dst = part_path.clone();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let mut in_f = std::fs::File::open(&src).map_err(|e| format!("{e}"))?;
            in_f.seek(SeekFrom::Start(offset))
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
            use std::io::Write;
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
        let (_, mid, _) = up_res?;
        if first_msg_id.is_none() {
            first_msg_id = mid;
        }
        offset += chunk_len;
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    Ok((
        format!("Split backup uploaded ({total_parts} parts)"),
        first_msg_id,
        total_parts,
    ))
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

    #[test]
    fn quick_hash_cross_device_dedup() {
        let mut tmp = std::env::temp_dir();
        tmp.push(format!("tv_qh_test_{}.jpg", now_secs()));
        let payload = vec![42u8; 2048];
        std::fs::write(&tmp, &payload).unwrap();
        let qh = compute_quick_hash(&tmp, payload.len() as u64).unwrap();
        let mut cfg = AppConfig::default();
        cfg.backup_folder_mode = "all_except_excluded".to_string();
        let mut st = crate::config::BackupState::default();
        st.uploaded_hashes.insert(qh);

        let item = android_bridge::DeviceMediaItem {
            id: 1,
            path: tmp.to_string_lossy().to_string(),
            name: "IMG_999.jpg".to_string(),
            mime: "image/jpeg".to_string(),
            size: payload.len() as u64,
            date_modified: 999999,
            kind: "photo".to_string(),
            bucket: "Camera".to_string(),
            width: 100,
            height: 100,
            duration_ms: 0,
        };
        let remaining = filter_pending_items(&cfg, &st, vec![item]);
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(remaining.len(), 0);
    }

    #[test]
    fn channel_manifest_loose_key_dedup() {
        let manifest = BackupChannelManifest {
            v: 2,
            app: "televault".to_string(),
            kind: "channel_manifest".to_string(),
            chat_id: -1004378007098,
            chat_title: "Personal Drive".to_string(),
            generated_at: 1766035200,
            newest_msg_id: 11340,
            counts_by_kind: HashMap::new(),
            total_entries: 1,
            entries: vec![ManifestScanEntry {
                msg_id: 11339,
                name: "PTT-20260826-WA0005.opus".to_string(),
                size: 12902,
                loose_key: loose_key("PTT-20260826-WA0005.opus", 12902),
                kind: "audio".to_string(),
                mime: "audio/opus".to_string(),
                date: 1766000000,
            }],
        };
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let parsed: BackupChannelManifest = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed.entries.len(), 1);
        let mut st = crate::config::BackupState::default();
        st.uploaded_loose_keys
            .insert(parsed.entries[0].loose_key.clone());
        let mut cfg = AppConfig::default();
        cfg.backup_folder_mode = "all_except_excluded".to_string();
        let item = android_bridge::DeviceMediaItem {
            id: 7,
            path: "/storage/emulated/0/WhatsApp/Media/WhatsApp Voice Notes/PTT-20260826-WA0005.opus"
                .to_string(),
            name: "PTT-20260826-WA0005.opus".to_string(),
            mime: "audio/opus".to_string(),
            size: 12902,
            date_modified: 123456,
            kind: "audio".to_string(),
            bucket: "WhatsApp Voice Notes".to_string(),
            width: 0,
            height: 0,
            duration_ms: 0,
        };
        let remaining = filter_pending_items(&cfg, &st, vec![item]);
        assert_eq!(remaining.len(), 0);
    }

    #[test]
    fn bot_credentials_optional_detection() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.upload_provider, "mtproto");
        assert!(!has_bot_credentials(&cfg));

        cfg.bot_token = "123:ABC".to_string();
        assert!(!has_bot_credentials(&cfg));

        cfg.bot_chat_id = "-1001234567890".to_string();
        assert!(has_bot_credentials(&cfg));
    }
}
