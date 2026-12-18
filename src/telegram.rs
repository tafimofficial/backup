use crate::config::{atomic_write, ConfigStore};
use crate::session::FileSession;
use grammers_client::media::{Attribute, Media, PhotoSize};
use grammers_client::message::{InputMessage, Message};
use grammers_client::peer::Peer;
use grammers_client::{Client, SignInError};
use grammers_mtsender::{ConnectionParams, SenderPool};
use grammers_session::types::{PeerId, PeerRef};
use grammers_session::Session;
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserSummary {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub phone: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DialogItem {
    pub id: i64,
    pub title: String,
    pub username: String,
    pub kind: String, // "channel" | "group" | "saved" | "user"
    pub can_post: bool,
    pub unread_count: i32,
    pub participants_count: Option<i32>,
    pub last_date: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaItem {
    pub peer_id: i64,
    pub msg_id: i32,
    pub kind: String,        // "image" | "video" | "file"
    pub source_kind: String, // "photo" | "document_image" | "video" | "document_video" | "document"
    pub from_document: bool,
    pub file_name: String,
    pub mime_type: String,
    pub size: u64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_secs: Option<f64>,
    pub caption: String,
    pub date: i64,
    pub has_thumb: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub split_msg_ids: Vec<i32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaPage {
    pub items: Vec<MediaItem>,
    pub next_offset_id: Option<i32>,
    pub has_more: bool,
    pub scanned: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct AuthResponse {
    pub state: String, // "needs_api" | "logged_out" | "awaiting_code" | "awaiting_2fa" | "authorized"
    pub hint: Option<String>,
    pub phone: Option<String>,
    pub user: Option<UserSummary>,
    pub message: Option<String>,
}

struct ActivePool {
    api_id: i32,
    proxy_url: String,
    client: Client,
    runner_task: JoinHandle<()>,
    updates_task: JoinHandle<()>,
}

struct MessageCache {
    map: HashMap<(i64, i32), Message>,
    order: VecDeque<(i64, i32)>,
}

impl MessageCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn insert(&mut self, peer_id: i64, msg: Message) {
        let key = (peer_id, msg.id());
        if !self.map.contains_key(&key) {
            self.order.push_back(key);
        }
        self.map.insert(key, msg);
        while self.order.len() > 350 {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn get(&self, peer_id: i64, msg_id: i32) -> Option<Message> {
        self.map.get(&(peer_id, msg_id)).cloned()
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[derive(Clone, Debug)]
pub struct RemoteReceiptScan {
    pub newest_msg_id: i32,
    pub scanned_messages: usize,
    pub receipts: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManifestScanEntry {
    pub msg_id: i32,
    pub name: String,
    pub size: u64,
    pub loose_key: String,
    pub kind: String,
    pub mime: String,
    pub date: i64,
}

#[derive(Clone, Debug)]
pub struct ChannelManifestScan {
    pub newest_msg_id: i32,
    pub scanned_messages: usize,
    pub entries: Vec<ManifestScanEntry>,
}

pub struct TelegramManager {
    config: Arc<ConfigStore>,
    pub session: Arc<FileSession>,
    active: Mutex<Option<ActivePool>>,
    pending_login: Mutex<Option<grammers_client::client::LoginToken>>,
    pending_password: Mutex<Option<grammers_client::client::PasswordToken>>,
    pending_phone: Mutex<Option<String>>,
    peers_cache: RwLock<HashMap<i64, PeerRef>>,
    dialogs_cache: RwLock<Vec<DialogItem>>,
    msg_cache: RwLock<MessageCache>,
    cached_me: RwLock<Option<UserSummary>>,
}

impl TelegramManager {
    pub fn new(config: Arc<ConfigStore>) -> Arc<Self> {
        let session = Arc::new(FileSession::load_or_new(config.paths.session_path.clone()));
        let persisted_me: Option<UserSummary> = std::fs::read(&config.paths.me_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        Arc::new(Self {
            config,
            session,
            active: Mutex::new(None),
            pending_login: Mutex::new(None),
            pending_password: Mutex::new(None),
            pending_phone: Mutex::new(None),
            peers_cache: RwLock::new(HashMap::new()),
            dialogs_cache: RwLock::new(Vec::new()),
            msg_cache: RwLock::new(MessageCache::new()),
            cached_me: RwLock::new(persisted_me),
        })
    }

    async fn persist_me(&self, summary: UserSummary) {
        if let Ok(bytes) = serde_json::to_vec(&summary) {
            let _ = atomic_write(&self.config.paths.me_path, &bytes);
        }
        *self.cached_me.write().await = Some(summary);
    }

    pub async fn get_client(&self) -> Result<Client, String> {
        let cfg = self.config.get_config();
        if cfg.api_id <= 0 || cfg.api_hash.trim().is_empty() {
            return Err("Telegram API ID and API Hash are not configured".to_string());
        }

        let mut guard = self.active.lock().await;
        if let Some(pool) = guard.as_ref() {
            if pool.api_id == cfg.api_id && pool.proxy_url == cfg.proxy_url {
                return Ok(pool.client.clone());
            }
        }

        if let Some(old) = guard.take() {
            old.client.disconnect();
            old.runner_task.abort();
            old.updates_task.abort();
        }

        let mut params = ConnectionParams::default();
        params.device_model = if self.config.device_model.is_empty() {
            "TeleVault Android".to_string()
        } else {
            format!("TeleVault ({})", self.config.device_model)
        };
        params.system_version = format!("Android {}", self.config.sdk_int.max(7));
        params.app_version = "1.0.0".to_string();
        if !cfg.proxy_url.trim().is_empty() {
            params.proxy_url = Some(cfg.proxy_url.trim().to_string());
        }

        let pool = SenderPool::with_configuration(Arc::clone(&self.session), cfg.api_id, params);
        let client = Client::new(pool.handle);
        let runner = pool.runner;
        let mut updates = pool.updates;

        let runner_task = tokio::spawn(async move {
            runner.run().await;
        });

        let sess = Arc::clone(&self.session);
        let updates_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    u = updates.recv() => {
                        if u.is_none() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {
                        sess.flush_if_dirty();
                    }
                }
            }
        });

        *guard = Some(ActivePool {
            api_id: cfg.api_id,
            proxy_url: cfg.proxy_url.clone(),
            client: client.clone(),
            runner_task,
            updates_task,
        });

        self.config
            .add_log("INFO", format!("MTProto client initialized (api_id={})", cfg.api_id));
        Ok(client)
    }

    pub async fn reset_connection(&self) {
        let mut guard = self.active.lock().await;
        if let Some(old) = guard.take() {
            old.client.disconnect();
            old.runner_task.abort();
            old.updates_task.abort();
        }
    }

    pub async fn auth_status(&self) -> AuthResponse {
        let cfg = self.config.get_config();
        if cfg.api_id <= 0 || cfg.api_hash.trim().is_empty() {
            return AuthResponse {
                state: "needs_api".to_string(),
                hint: None,
                phone: None,
                user: None,
                message: Some("Enter Telegram API ID & API Hash to connect".to_string()),
            };
        }

        if let Some(pw) = self.pending_password.lock().await.as_ref() {
            return AuthResponse {
                state: "awaiting_2fa".to_string(),
                hint: pw.hint().map(|s| s.to_string()),
                phone: self.pending_phone.lock().await.clone(),
                user: None,
                message: None,
            };
        }

        if self.pending_login.lock().await.is_some() {
            return AuthResponse {
                state: "awaiting_code".to_string(),
                hint: None,
                phone: self.pending_phone.lock().await.clone(),
                user: None,
                message: None,
            };
        }

        let has_key = self.session.has_auth_key();
        let cached_user = self.cached_me.read().await.clone();
        if !has_key && cached_user.is_none() {
            return AuthResponse {
                state: "logged_out".to_string(),
                hint: None,
                phone: None,
                user: None,
                message: None,
            };
        }

        match self.get_client().await {
            Ok(client) => match client.is_authorized().await {
                Ok(true) => {
                    let me = self.fetch_me(&client).await.ok().or(cached_user);
                    let _ = self.session.save_now();
                    AuthResponse {
                        state: "authorized".to_string(),
                        hint: None,
                        phone: me.as_ref().map(|u| u.phone.clone()),
                        user: me,
                        message: None,
                    }
                }
                Ok(false) => {
                    // Only treat as logged out when Telegram explicitly says unauthorized (401)
                    AuthResponse {
                        state: "logged_out".to_string(),
                        hint: None,
                        phone: None,
                        user: None,
                        message: None,
                    }
                }
                Err(e) => {
                    // Offline or transient reconnect error: NEVER kick the user back to Login if key exists!
                    AuthResponse {
                        state: if has_key || cached_user.is_some() {
                            "authorized".to_string()
                        } else {
                            "logged_out".to_string()
                        },
                        hint: None,
                        phone: cached_user.as_ref().map(|u| u.phone.clone()),
                        user: cached_user,
                        message: Some(format!("Connection warning: {e}")),
                    }
                }
            },
            Err(e) => AuthResponse {
                state: if has_key || cached_user.is_some() {
                    "authorized".to_string()
                } else {
                    "logged_out".to_string()
                },
                hint: None,
                phone: cached_user.as_ref().map(|u| u.phone.clone()),
                user: cached_user,
                message: Some(e),
            },
        }
    }

    async fn fetch_me(&self, client: &Client) -> Result<UserSummary, String> {
        if let Some(me) = self.cached_me.read().await.clone() {
            return Ok(me);
        }
        let user = client.get_me().await.map_err(|e| format!("{e}"))?;
        let summary = UserSummary {
            id: user.id().bare_id_unchecked(),
            first_name: user.first_name().unwrap_or("").to_string(),
            last_name: user.last_name().unwrap_or("").to_string(),
            username: user.username().unwrap_or("").to_string(),
            phone: user.phone().unwrap_or("").to_string(),
        };
        self.persist_me(summary.clone()).await;
        Ok(summary)
    }

    pub async fn request_code(
        &self,
        phone: String,
        api_id: Option<i32>,
        api_hash: Option<String>,
    ) -> Result<AuthResponse, String> {
        if let (Some(id), Some(hash)) = (api_id, api_hash) {
            if id > 0 && !hash.trim().is_empty() {
                let mut cfg = self.config.get_config();
                cfg.api_id = id;
                cfg.api_hash = hash.trim().to_string();
                self.config
                    .save_config(cfg)
                    .map_err(|e| format!("Failed saving API credentials: {e}"))?;
            }
        }

        let cfg = self.config.get_config();
        if cfg.api_id <= 0 || cfg.api_hash.trim().is_empty() {
            return Err("Please set valid Telegram API ID & API Hash first".to_string());
        }

        let clean_phone = phone.trim().to_string();
        if clean_phone.is_empty() {
            return Err("Phone number is required (e.g. +8801XXXXXXXXX)".to_string());
        }

        let client = self.get_client().await?;
        let token = client
            .request_login_code(&clean_phone, cfg.api_hash.trim())
            .await
            .map_err(|e| format!("Failed to request OTP: {e}"))?;

        *self.pending_login.lock().await = Some(token);
        *self.pending_password.lock().await = None;
        *self.pending_phone.lock().await = Some(clean_phone.clone());
        let _ = self.session.save_now();
        self.config
            .add_log("INFO", format!("Requested OTP code for {clean_phone}"));

        Ok(AuthResponse {
            state: "awaiting_code".to_string(),
            hint: None,
            phone: Some(clean_phone),
            user: None,
            message: Some("OTP code sent via Telegram app or SMS".to_string()),
        })
    }

    pub async fn submit_code(&self, code: String) -> Result<AuthResponse, String> {
        let code = code.trim().to_string();
        if code.is_empty() {
            return Err("OTP code is required".to_string());
        }
        let token = self
            .pending_login
            .lock()
            .await
            .take()
            .ok_or_else(|| "No active login request. Request OTP first.".to_string())?;

        let client = self.get_client().await?;
        match client.sign_in(&token, &code).await {
            Ok(user) => {
                let summary = UserSummary {
                    id: user.id().bare_id_unchecked(),
                    first_name: user.first_name().unwrap_or("").to_string(),
                    last_name: user.last_name().unwrap_or("").to_string(),
                    username: user.username().unwrap_or("").to_string(),
                    phone: user.phone().unwrap_or("").to_string(),
                };
                self.persist_me(summary.clone()).await;
                let _ = self.session.save_now();
                *self.pending_phone.lock().await = None;
                self.config.add_log("INFO", "Signed in successfully with OTP");
                Ok(AuthResponse {
                    state: "authorized".to_string(),
                    hint: None,
                    phone: Some(summary.phone.clone()),
                    user: Some(summary),
                    message: None,
                })
            }
            Err(SignInError::PasswordRequired(pw_token)) => {
                let hint = pw_token.hint().map(|s| s.to_string());
                *self.pending_password.lock().await = Some(pw_token);
                self.config.add_log("INFO", "2FA password required");
                Ok(AuthResponse {
                    state: "awaiting_2fa".to_string(),
                    hint,
                    phone: self.pending_phone.lock().await.clone(),
                    user: None,
                    message: Some("2-Step Verification password required".to_string()),
                })
            }
            Err(SignInError::InvalidCode) => {
                // Restore token so user can re-enter code without requesting a new one
                *self.pending_login.lock().await = Some(token);
                Err("Invalid OTP code. Please check and try again.".to_string())
            }
            Err(SignInError::SignUpRequired) => {
                Err("This phone number does not have a Telegram account yet.".to_string())
            }
            Err(SignInError::Other(e)) => {
                *self.pending_login.lock().await = Some(token);
                Err(format!("Login error: {e}"))
            }
            Err(e) => Err(format!("Login error: {e}")),
        }
    }

    pub async fn submit_password(&self, password: String) -> Result<AuthResponse, String> {
        let pw_token = self
            .pending_password
            .lock()
            .await
            .take()
            .ok_or_else(|| "No pending 2FA session".to_string())?;
        let client = self.get_client().await?;

        match client.check_password(pw_token, password.as_bytes()).await {
            Ok(user) => {
                let summary = UserSummary {
                    id: user.id().bare_id_unchecked(),
                    first_name: user.first_name().unwrap_or("").to_string(),
                    last_name: user.last_name().unwrap_or("").to_string(),
                    username: user.username().unwrap_or("").to_string(),
                    phone: user.phone().unwrap_or("").to_string(),
                };
                self.persist_me(summary.clone()).await;
                let _ = self.session.save_now();
                *self.pending_phone.lock().await = None;
                self.config.add_log("INFO", "Signed in with 2FA password");
                Ok(AuthResponse {
                    state: "authorized".to_string(),
                    hint: None,
                    phone: Some(summary.phone.clone()),
                    user: Some(summary),
                    message: None,
                })
            }
            Err(SignInError::InvalidPassword(pw_token)) => {
                *self.pending_password.lock().await = Some(pw_token);
                Err("Incorrect 2FA password. Please try again.".to_string())
            }
            Err(e) => Err(format!("2FA verification failed: {e}")),
        }
    }

    pub async fn cancel_pending_login(&self) {
        *self.pending_login.lock().await = None;
        *self.pending_password.lock().await = None;
        *self.pending_phone.lock().await = None;
    }

    pub async fn logout(&self) -> Result<(), String> {
        if let Ok(client) = self.get_client().await {
            let _ = client.sign_out().await;
            client.disconnect();
        }
        self.reset_connection().await;
        let _ = self.session.clear();
        let _ = std::fs::remove_file(&self.config.paths.me_path);
        self.cancel_pending_login().await;
        *self.cached_me.write().await = None;
        self.peers_cache.write().await.clear();
        self.dialogs_cache.write().await.clear();
        self.msg_cache.write().await.clear();
        self.config.add_log("INFO", "Logged out from Telegram");
        Ok(())
    }

    pub async fn list_dialogs(&self, force_refresh: bool) -> Result<Vec<DialogItem>, String> {
        if !force_refresh {
            let cached = self.dialogs_cache.read().await;
            if !cached.is_empty() {
                return Ok(cached.clone());
            }
        }

        let client = self.get_client().await?;
        let mut iter = client.iter_dialogs();
        let mut items = Vec::new();
        let mut peer_map = HashMap::new();

        while let Some(dialog) = iter.next().await.map_err(|e| format!("Failed loading chats: {e}"))? {
            let peer = dialog.peer();
            let pref = dialog.peer_ref();
            let id = pref.id.bot_api_dialog_id_unchecked();
            peer_map.insert(id, pref);

            let (kind, title, username, can_post, participants_count) = match peer {
                Peer::Channel(ch) => {
                    let post = ch.raw.creator
                        || ch
                            .raw
                            .admin_rights
                            .as_ref()
                            .is_some_and(|tl::enums::ChatAdminRights::Rights(r)| r.post_messages);
                    (
                        "channel".to_string(),
                        ch.title().to_string(),
                        ch.username().unwrap_or("").to_string(),
                        post,
                        ch.raw.participants_count,
                    )
                }
                Peer::Group(gr) => {
                    let (post, count) = match &gr.raw {
                        tl::enums::Chat::Chat(c) => (!c.left && !c.deactivated, Some(c.participants_count)),
                        tl::enums::Chat::Channel(c) => {
                            let banned_send = c
                                .default_banned_rights
                                .as_ref()
                                .is_some_and(|tl::enums::ChatBannedRights::Rights(r)| r.send_messages);
                            let admin_send = c.creator || c.admin_rights.is_some();
                            (!c.left && (!banned_send || admin_send), c.participants_count)
                        }
                        _ => (false, None),
                    };
                    (
                        "group".to_string(),
                        gr.title().unwrap_or("Group").to_string(),
                        gr.username().unwrap_or("").to_string(),
                        post,
                        count,
                    )
                }
                Peer::User(u) => {
                    let is_self = u.is_self();
                    let name = if is_self {
                        "Saved Messages".to_string()
                    } else {
                        let f = u.full_name();
                        if f.trim().is_empty() {
                            format!("User {}", id)
                        } else {
                            f
                        }
                    };
                    (
                        if is_self { "saved" } else { "user" }.to_string(),
                        name,
                        u.username().unwrap_or("").to_string(),
                        true,
                        None,
                    )
                }
                Peer::Community(c) => (
                    "group".to_string(),
                    c.raw.title.clone(),
                    String::new(),
                    false,
                    None,
                ),
            };

            let unread_count = match &dialog.raw {
                tl::enums::Dialog::Dialog(d) => d.unread_count,
                _ => 0,
            };
            let last_date = dialog
                .last_message
                .as_ref()
                .map(|m| m.date().as_second())
                .unwrap_or(0);

            items.push(DialogItem {
                id,
                title,
                username,
                kind,
                can_post,
                unread_count,
                participants_count,
                last_date,
            });
        }

        // Prioritize Saved Messages, Channels, Groups, then Users
        items.sort_by(|a, b| {
            let rank = |k: &str| match k {
                "saved" => 0,
                "channel" => 1,
                "group" => 2,
                _ => 3,
            };
            rank(&a.kind)
                .cmp(&rank(&b.kind))
                .then_with(|| b.last_date.cmp(&a.last_date))
        });

        *self.peers_cache.write().await = peer_map;
        *self.dialogs_cache.write().await = items.clone();
        let _ = self.session.save_now();
        Ok(items)
    }

    pub async fn resolve_peer_ref(&self, dialog_id: i64) -> Result<PeerRef, String> {
        if let Some(pref) = self.peers_cache.read().await.get(&dialog_id).copied() {
            return Ok(pref);
        }
        let pid = PeerId::from_bot_api_dialog_id(dialog_id)
            .ok_or_else(|| format!("Invalid peer id {dialog_id}"))?;
        if let Ok(Some(pref)) = self.session.peer_ref(pid).await {
            self.peers_cache.write().await.insert(dialog_id, pref);
            return Ok(pref);
        }
        // Fallback: refresh dialogs once to populate peer hashes
        let _ = self.list_dialogs(true).await?;
        self.peers_cache
            .read()
            .await
            .get(&dialog_id)
            .copied()
            .ok_or_else(|| format!("Chat {dialog_id} not found in dialogs"))
    }

    /// Scans messages chronologically (newest first) from `offset_id` and classifies both
    /// standard Photos/Videos AND Documents that are actually Images/Videos!
    pub async fn list_media(
        &self,
        peer_id: i64,
        filter: &str,
        offset_id: i32,
        limit: usize,
    ) -> Result<MediaPage, String> {
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let target_limit = limit.clamp(1, 60);
        let max_scan = 450usize;

        let mut iter = client.iter_messages(pref);
        if offset_id > 0 {
            iter = iter.offset_id(offset_id);
        }

        let mut items: Vec<MediaItem> = Vec::with_capacity(target_limit);
        enum ScanSlot {
            Single(MediaItem),
            Split(String),
        }
        let mut slots: Vec<ScanSlot> = Vec::new();
        let mut split_groups: HashMap<String, Vec<(usize, MediaItem)>> = HashMap::new();
        let mut scanned = 0usize;
        let mut last_seen_id: Option<i32> = None;
        let mut hit_end = false;
        let mut single_match_count = 0usize;

        loop {
            if (single_match_count + split_groups.len()) >= target_limit && scanned >= target_limit * 2 {
                let has_pending_split_tail = slots
                    .last()
                    .is_some_and(|s| matches!(s, ScanSlot::Split(_)));
                if !has_pending_split_tail || scanned >= max_scan {
                    break;
                }
            }
            if scanned >= max_scan {
                break;
            }
            match iter.next().await.map_err(|e| format!("Failed loading messages: {e}"))? {
                Some(msg) => {
                    scanned += 1;
                    last_seen_id = Some(msg.id());
                    if let Some(item) = classify_message_media(peer_id, &msg) {
                        if item.file_name.ends_with(".tvbackup.json")
                            || item.file_name.ends_with(".tvmanifest.json")
                        {
                            continue;
                        }
                        if let Some((base_name, part_num)) = parse_split_part_name(&item.file_name) {
                            let base_key = base_name.to_ascii_lowercase();
                            self.msg_cache.write().await.insert(peer_id, msg);
                            if !split_groups.contains_key(&base_key) {
                                slots.push(ScanSlot::Split(base_key.clone()));
                            }
                            split_groups
                                .entry(base_key)
                                .or_default()
                                .push((part_num, item));
                            continue;
                        }

                        let matches = match filter {
                            "media" => item.kind == "image" || item.kind == "video",
                            "photos" => item.kind == "image",
                            "videos" => item.kind == "video",
                            "audio" => item.kind == "audio",
                            "files" => item.kind == "file",
                            _ => true,
                        };
                        if matches {
                            self.msg_cache.write().await.insert(peer_id, msg);
                            slots.push(ScanSlot::Single(item));
                            single_match_count += 1;
                        }
                    }
                }
                None => {
                    hit_end = true;
                    break;
                }
            }
        }

        for slot in slots {
            match slot {
                ScanSlot::Single(item) => items.push(item),
                ScanSlot::Split(base_key) => {
                    let Some(mut parts) = split_groups.remove(&base_key) else {
                        continue;
                    };
                    parts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.msg_id.cmp(&b.1.msg_id)));
                    let Some((_, first)) = parts.first().cloned() else {
                        continue;
                    };
                    let base_name = parse_split_part_name(&first.file_name)
                        .map(|(b, _)| b.to_string())
                        .unwrap_or_else(|| first.file_name.clone());
                    let eff_mime = mime_from_filename(&base_name).to_string();
                    let (kind, source_kind) = if eff_mime.starts_with("video/") {
                        ("video".to_string(), "split_video".to_string())
                    } else if eff_mime.starts_with("audio/") {
                        ("audio".to_string(), "split_audio".to_string())
                    } else if eff_mime.starts_with("image/") {
                        ("image".to_string(), "split_image".to_string())
                    } else {
                        ("file".to_string(), "split_file".to_string())
                    };
                    let matches = match filter {
                        "media" => kind == "image" || kind == "video",
                        "photos" => kind == "image",
                        "videos" => kind == "video",
                        "audio" => kind == "audio",
                        "files" => kind == "file",
                        _ => true,
                    };
                    if !matches {
                        continue;
                    }
                    let total_size: u64 = parts.iter().map(|(_, it)| it.size).sum();
                    let split_ids: Vec<i32> = parts.iter().map(|(_, it)| it.msg_id).collect();
                    let part_cnt = split_ids.len();
                    items.push(MediaItem {
                        peer_id,
                        msg_id: first.msg_id,
                        kind: kind.clone(),
                        source_kind,
                        from_document: true,
                        file_name: base_name,
                        mime_type: eff_mime,
                        size: total_size,
                        width: first.width,
                        height: first.height,
                        duration_secs: first.duration_secs,
                        caption: format!("Split {kind} ({part_cnt} parts)"),
                        date: first.date,
                        has_thumb: first.has_thumb,
                        split_msg_ids: split_ids,
                    });
                }
            }
        }

        Ok(MediaPage {
            items,
            next_offset_id: if hit_end { None } else { last_seen_id },
            has_more: !hit_end && last_seen_id.is_some(),
            scanned,
        })
    }

    pub async fn get_message(&self, peer_id: i64, msg_id: i32) -> Result<Message, String> {
        if let Some(m) = self.msg_cache.read().await.get(peer_id, msg_id) {
            return Ok(m);
        }
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let mut msgs = client
            .get_messages_by_id(pref, &[msg_id])
            .await
            .map_err(|e| format!("get_messages_by_id failed: {e}"))?;
        let msg = msgs
            .pop()
            .flatten()
            .ok_or_else(|| format!("Message {msg_id} not found"))?;
        self.msg_cache.write().await.insert(peer_id, msg.clone());
        Ok(msg)
    }

    pub async fn upload_file_to_channel(
        &self,
        peer_id: i64,
        file_path: &Path,
        file_name: &str,
        mime: &str,
        kind: &str,
        width: i32,
        height: i32,
        duration_ms: i64,
        upload_mode: &str,
    ) -> Result<i32, String> {
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;

        let meta = tokio::fs::metadata(file_path)
            .await
            .map_err(|e| format!("Cannot read file {}: {e}", file_path.display()))?;
        let size = meta.len() as usize;
        if size == 0 {
            return Err("File is empty".to_string());
        }

        let mut file = tokio::fs::File::open(file_path)
            .await
            .map_err(|e| format!("Cannot open file: {e}"))?;
        let uploaded = client
            .upload_stream(&mut file, size, file_name.to_string())
            .await
            .map_err(|e| format!("Upload failed: {e}"))?;

        let send_as_media = upload_mode == "media";
        let input_msg = if send_as_media && kind == "photo" && size <= 10 * 1024 * 1024 {
            InputMessage::new().text("").photo(uploaded)
        } else if send_as_media && kind == "video" {
            let mut m = InputMessage::new()
                .text("")
                .mime_type(if mime.is_empty() { "video/mp4" } else { mime })
                .document(uploaded);
            if duration_ms > 0 || (width > 0 && height > 0) {
                m = m.attribute(Attribute::Video {
                    round_message: false,
                    supports_streaming: true,
                    duration: Duration::from_millis(duration_ms.max(0) as u64),
                    w: width.max(0),
                    h: height.max(0),
                });
            }
            m
        } else {
            // Original lossless document backup (preserves exact bytes & filename!)
            let effective_mime = if mime.is_empty() {
                mime_from_filename(file_name)
            } else {
                mime
            };
            InputMessage::new()
                .text("")
                .mime_type(effective_mime)
                .file(uploaded)
        };

        let sent = client
            .send_message(pref, input_msg)
            .await
            .map_err(|e| format!("Send message failed: {e}"))?;
        Ok(sent.id())
    }

    pub async fn get_saved_peer_id(&self) -> Result<i64, String> {
        let dialogs = self.list_dialogs(false).await?;
        if let Some(saved) = dialogs.into_iter().find(|d| d.kind == "saved") {
            return Ok(saved.id);
        }
        let dialogs = self.list_dialogs(true).await?;
        dialogs
            .into_iter()
            .find(|d| d.kind == "saved")
            .map(|d| d.id)
            .ok_or_else(|| "Saved Messages dialog not found. Please log in with Telegram first.".to_string())
    }

    pub async fn create_private_folder_chat(&self, title: &str) -> Result<DialogItem, String> {
        let clean = title.trim();
        if clean.is_empty() {
            return Err("Folder name cannot be empty".to_string());
        }
        let client = self.get_client().await?;
        let updates = client
            .invoke(&tl::functions::channels::CreateChannel {
                broadcast: false,
                megagroup: true,
                for_import: false,
                forum: false,
                title: clean.to_string(),
                about: "TeleVault Cloud Drive folder (private storage group)".to_string(),
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await
            .map_err(|e| format!("Create cloud group failed: {e}"))?;

        let chats = match updates {
            tl::enums::Updates::Updates(u) => u.chats,
            tl::enums::Updates::Combined(u) => u.chats,
            _ => Vec::new(),
        };
        let created_dialog_id = chats.into_iter().find_map(|ch| match ch {
            tl::enums::Chat::Channel(c) => Some(-1_000_000_000_000i64 - c.id),
            _ => None,
        });

        let dialogs = self.list_dialogs(true).await?;
        if let Some(target_id) = created_dialog_id {
            if let Some(found) = dialogs.iter().find(|d| d.id == target_id) {
                return Ok(found.clone());
            }
        }
        dialogs
            .into_iter()
            .find(|d| d.title == clean)
            .ok_or_else(|| "Created private folder group, please refresh Channels".to_string())
    }

    pub async fn upload_file_with_caption(
        &self,
        peer_id: i64,
        file_path: &Path,
        file_name: &str,
        mime: &str,
        caption: &str,
        as_media: bool,
    ) -> Result<i32, String> {
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let meta = tokio::fs::metadata(file_path)
            .await
            .map_err(|e| format!("Cannot read {}: {e}", file_path.display()))?;
        let size = meta.len() as usize;
        if size == 0 {
            return Err("File is empty".to_string());
        }

        let mut file = tokio::fs::File::open(file_path)
            .await
            .map_err(|e| format!("Cannot open {}: {e}", file_path.display()))?;
        let uploaded = client
            .upload_stream(&mut file, size, file_name.to_string())
            .await
            .map_err(|e| format!("Upload stream failed: {e}"))?;

        let eff_mime = if mime.trim().is_empty() {
            mime_from_filename(file_name)
        } else {
            mime.trim()
        };

        let msg = if as_media && eff_mime.starts_with("image/") && size <= 10 * 1024 * 1024 {
            InputMessage::new().text(caption).photo(uploaded)
        } else if as_media && eff_mime.starts_with("video/") {
            InputMessage::new()
                .text(caption)
                .mime_type(eff_mime)
                .document(uploaded)
        } else {
            InputMessage::new()
                .text(caption)
                .mime_type(eff_mime)
                .file(uploaded)
        };

        let sent = client
            .send_message(pref, msg)
            .await
            .map_err(|e| format!("Send file failed: {e}"))?;
        Ok(sent.id())
    }

    pub async fn download_message_to_path(
        &self,
        peer_id: i64,
        msg_id: i32,
        dest: &Path,
    ) -> Result<u64, String> {
        let client = self.get_client().await?;
        let msg = self.get_message(peer_id, msg_id).await?;
        let media = msg
            .media()
            .ok_or_else(|| format!("Message {msg_id} has no media"))?;
        match media {
            Media::Photo(p) => client
                .download_media(&p, dest)
                .await
                .map_err(|e| format!("Download photo failed: {e}"))?,
            Media::Document(d) => client
                .download_media(&d, dest)
                .await
                .map_err(|e| format!("Download document failed: {e}"))?,
            _ => return Err("Unsupported media for download".to_string()),
        }
        let len = tokio::fs::metadata(dest).await.map(|m| m.len()).unwrap_or(0);
        Ok(len)
    }

    /// Scans channel/chat messages newer than `min_msg_id` for `*.tvbackup.json` sidecar receipts
    /// so logging in on another device or reinstalling restores what was already uploaded.
    pub async fn scan_backup_receipt_files(
        &self,
        peer_id: i64,
        min_msg_id: i32,
        temp_dir: &Path,
    ) -> Result<RemoteReceiptScan, String> {
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let mut iter = client.iter_messages(pref);
        let max_scan = 8000usize;
        let mut newest_msg_id = min_msg_id;
        let mut scanned_messages = 0usize;
        let mut receipts = Vec::new();
        let _ = tokio::fs::create_dir_all(temp_dir).await;

        while scanned_messages < max_scan {
            let msg_opt = iter
                .next()
                .await
                .map_err(|e| format!("Failed scanning cloud receipts: {e}"))?;
            let Some(msg) = msg_opt else {
                break;
            };
            let mid = msg.id();
            if newest_msg_id < mid {
                newest_msg_id = mid;
            }
            if min_msg_id > 0 && mid <= min_msg_id {
                break;
            }
            scanned_messages += 1;

            if let Some(Media::Document(doc)) = msg.media() {
                let fname = doc.name().unwrap_or("");
                let sz = doc.size().unwrap_or(0);
                if fname.ends_with(".tvbackup.json") && sz > 0 && sz <= 64 * 1024 * 1024 {
                    let tmp = temp_dir.join(format!("tvrcpt_{peer_id}_{mid}.json"));
                    if client.download_media(&doc, &tmp).await.is_ok() {
                        if let Ok(bytes) = tokio::fs::read(&tmp).await {
                            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                                receipts.push(val);
                            }
                        }
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
            }
        }

        Ok(RemoteReceiptScan {
            newest_msg_id,
            scanned_messages,
            receipts,
        })
    }

    /// Scans an entire channel/chat history once and catalogs all uploaded photos, videos, audio,
    /// and documents into compact manifest entries so existing uploads never duplicate later.
    pub async fn scan_all_channel_entries_for_manifest<F>(
        &self,
        peer_id: i64,
        mut on_progress: F,
    ) -> Result<ChannelManifestScan, String>
    where
        F: FnMut(usize, usize),
    {
        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let mut iter = client.iter_messages(pref);
        let max_scan = 250_000usize;
        let mut newest_msg_id = 0i32;
        let mut scanned_messages = 0usize;
        let mut entries = Vec::new();

        while scanned_messages < max_scan {
            let msg_opt = iter
                .next()
                .await
                .map_err(|e| format!("Failed scanning channel history: {e}"))?;
            let Some(msg) = msg_opt else {
                break;
            };
            let mid = msg.id();
            if newest_msg_id < mid {
                newest_msg_id = mid;
            }
            scanned_messages += 1;

            if let Some(item) = classify_message_media(peer_id, &msg) {
                if !item.file_name.ends_with(".tvbackup.json") {
                    let loose = if item.size > 0 && item.source_kind != "photo" {
                        format!("{}:{}", item.size, item.file_name.trim().to_ascii_lowercase())
                    } else {
                        String::new()
                    };
                    entries.push(ManifestScanEntry {
                        msg_id: mid,
                        name: item.file_name,
                        size: item.size,
                        loose_key: loose,
                        kind: item.kind,
                        mime: item.mime_type,
                        date: item.date,
                    });
                }
            }

            if scanned_messages % 400 == 0 {
                on_progress(scanned_messages, entries.len());
            }
            if scanned_messages % 1000 == 0 {
                tokio::time::sleep(Duration::from_millis(45)).await;
            }
        }
        on_progress(scanned_messages, entries.len());

        Ok(ChannelManifestScan {
            newest_msg_id,
            scanned_messages,
            entries,
        })
    }

    pub async fn resolve_chat_target_id(&self, raw: &str) -> Result<i64, String> {
        let trimmed = raw.trim();
        if let Ok(id) = trimmed.parse::<i64>() {
            return Ok(id);
        }
        let clean = trimmed.trim_start_matches('@').to_ascii_lowercase();
        if clean.is_empty() {
            return Err("Empty channel identifier".to_string());
        }
        let dialogs = self.list_dialogs(false).await?;
        if let Some(d) = dialogs
            .into_iter()
            .find(|d| !d.username.is_empty() && d.username.to_ascii_lowercase() == clean)
        {
            return Ok(d.id);
        }
        let dialogs2 = self.list_dialogs(true).await?;
        dialogs2
            .into_iter()
            .find(|d| !d.username.is_empty() && d.username.to_ascii_lowercase() == clean)
            .map(|d| d.id)
            .ok_or_else(|| format!("Channel {trimmed} not found in account dialogs"))
    }

    /// Resolves neighboring `.part001`, `.part002`, ... document messages around `anchor_msg_id`
    /// so split files uploaded sequentially can stream seamlessly end-to-end.
    pub async fn resolve_split_parts_around(
        &self,
        peer_id: i64,
        anchor_msg_id: i32,
    ) -> Result<Option<(String, Vec<(grammers_client::media::Document, u64)>)>, String> {
        let anchor = self.get_message(peer_id, anchor_msg_id).await?;
        let Some(anchor_info) = classify_message_media(peer_id, &anchor) else {
            return Ok(None);
        };
        let Some((base_name, _)) = parse_split_part_name(&anchor_info.file_name) else {
            return Ok(None);
        };
        let base_lower = base_name.to_ascii_lowercase();
        let base_owned = base_name.to_string();

        let client = self.get_client().await?;
        let pref = self.resolve_peer_ref(peer_id).await?;
        let ids: Vec<i32> = (anchor_msg_id.saturating_sub(24)..=anchor_msg_id.saturating_add(24))
            .filter(|&id| id > 0)
            .collect();
        let msgs = client
            .get_messages_by_id(pref, &ids)
            .await
            .map_err(|e| format!("Failed loading split parts: {e}"))?;

        let mut found: Vec<(usize, i32, grammers_client::media::Document, u64)> = Vec::new();
        for msg in msgs.into_iter().flatten() {
            let mid = msg.id();
            if let Some(Media::Document(doc)) = msg.media() {
                let name = doc.name().unwrap_or("");
                if let Some((b, part_num)) = parse_split_part_name(name) {
                    if b.to_ascii_lowercase() == base_lower {
                        let sz = doc.size().unwrap_or(0) as u64;
                        self.msg_cache.write().await.insert(peer_id, msg);
                        if sz > 0 {
                            found.push((part_num, mid, doc, sz));
                        }
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        if found.len() <= 1 {
            return Ok(None);
        }
        let docs = found.into_iter().map(|(_, _, d, sz)| (d, sz)).collect();
        Ok(Some((base_owned, docs)))
    }
}

pub fn parse_split_part_name(name: &str) -> Option<(&str, usize)> {
    let idx = name.rfind(".part")?;
    let suffix = &name[idx + 5..];
    if suffix.len() < 2 || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let part_num = suffix.parse::<usize>().ok()?;
    let base = &name[..idx];
    if base.is_empty() || part_num == 0 {
        return None;
    }
    Some((base, part_num))
}

pub fn mime_from_filename(name: &str) -> &'static str {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "heic" | "heif" => "image/heic",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "ts" => "video/mp2t",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "rar" => "application/vnd.rar",
        "apk" => "application/vnd.android.package-archive",
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "txt" => "text/plain",
        "json" => "application/json",
        "csv" => "text/csv",
        _ => "application/octet-stream",
    }
}

pub fn classify_message_media(peer_id: i64, msg: &Message) -> Option<MediaItem> {
    let media = msg.media()?;
    let date = msg.date().as_second();
    let caption = msg.text().to_string();

    match media {
        Media::Photo(photo) => {
            let mut max_w = None;
            let mut max_h = None;
            let thumbs = photo.thumbs();
            let has_thumb = !thumbs.is_empty();
            for t in &thumbs {
                match t {
                    PhotoSize::Size(s) => {
                        if max_w.unwrap_or(0) < s.width {
                            max_w = Some(s.width);
                            max_h = Some(s.height);
                        }
                    }
                    PhotoSize::Progressive(s) => {
                        if max_w.unwrap_or(0) < s.width {
                            max_w = Some(s.width);
                            max_h = Some(s.height);
                        }
                    }
                    _ => {}
                }
            }
            Some(MediaItem {
                peer_id,
                msg_id: msg.id(),
                kind: "image".to_string(),
                source_kind: "photo".to_string(),
                from_document: false,
                file_name: format!("photo_{}.jpg", msg.id()),
                mime_type: "image/jpeg".to_string(),
                size: photo.size().unwrap_or(0) as u64,
                width: max_w,
                height: max_h,
                duration_secs: None,
                caption,
                date,
                has_thumb,
                split_msg_ids: Vec::new(),
            })
        }
        Media::Document(doc) => {
            let mime = doc.mime_type().unwrap_or("").to_ascii_lowercase();
            let raw_name = doc.name().unwrap_or("").to_string();
            let ext = raw_name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            // Skip animated vector stickers (.tgs) from media gallery
            let is_tgs = mime == "application/x-tgsticker" || ext == "tgs";
            let is_sticker = grammers_client::media::Sticker::from_document(&doc).is_some();

            let mut has_video_attr = false;
            let mut has_image_attr = false;
            if let Some(tl::enums::Document::Document(d)) = doc.raw.document.as_ref() {
                for attr in &d.attributes {
                    match attr {
                        tl::enums::DocumentAttribute::Video(_) => has_video_attr = true,
                        tl::enums::DocumentAttribute::ImageSize(_) => has_image_attr = true,
                        _ => {}
                    }
                }
            }

            let is_video_ext = matches!(
                ext.as_str(),
                "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "3gp" | "flv" | "ts" | "mpeg"
                    | "mpg" | "wmv" | "ogv"
            );
            let is_image_ext = matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif"
                    | "tif" | "tiff" | "jfif" | "dng"
            );
            let is_audio_ext = matches!(
                ext.as_str(),
                "mp3" | "m4a" | "m4b" | "ogg" | "opus" | "flac" | "wav" | "aac" | "wma" | "amr"
            );

            let is_video = !is_tgs
                && (mime.starts_with("video/") || has_video_attr || is_video_ext);
            let is_image = !is_tgs
                && !is_video
                && !is_sticker
                && (mime.starts_with("image/") || is_image_ext || (has_image_attr && mime != "application/pdf"));
            let is_audio = !is_tgs
                && !is_video
                && !is_image
                && !is_sticker
                && (mime.starts_with("audio/") || is_audio_ext);

            let (kind, source_kind, from_document) = if is_video {
                (
                    "video".to_string(),
                    if has_video_attr {
                        "video".to_string()
                    } else {
                        "document_video".to_string()
                    },
                    !has_video_attr,
                )
            } else if is_image {
                (
                    "image".to_string(),
                    "document_image".to_string(),
                    true,
                )
            } else if is_audio {
                ("audio".to_string(), "audio".to_string(), true)
            } else {
                ("file".to_string(), "document".to_string(), true)
            };

            let file_name = if raw_name.is_empty() {
                let fallback_ext = match kind.as_str() {
                    "video" => "mp4",
                    "image" => "jpg",
                    _ => "bin",
                };
                format!("tg_{}_{}.{}", msg.id(), doc.id(), fallback_ext)
            } else {
                raw_name
            };

            let effective_mime = if mime.is_empty() || mime == "application/octet-stream" {
                mime_from_filename(&file_name).to_string()
            } else {
                mime
            };

            let (width, height) = doc
                .resolution()
                .map(|(w, h)| (Some(w), Some(h)))
                .unwrap_or((None, None));
            let has_thumb = !doc.thumbs().is_empty() || is_image || is_video;

            Some(MediaItem {
                peer_id,
                msg_id: msg.id(),
                kind,
                source_kind,
                from_document,
                file_name,
                mime_type: effective_mime,
                size: doc.size().unwrap_or(0) as u64,
                width,
                height,
                duration_secs: doc.duration(),
                caption,
                date,
                has_thumb,
                split_msg_ids: Vec::new(),
            })
        }
        _ => None,
    }
}
