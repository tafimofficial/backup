use crate::config::{atomic_write, now_secs, ConfigStore};
use crate::telegram::{mime_from_filename, TelegramManager};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::sync::RwLock as AsyncRwLock;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const VAULT_MAGIC: &[u8; 8] = b"TVLTENC1";
const VAULT_CHUNK_SIZE: usize = 1024 * 1024; // 1 MB AEAD chunks for low-RAM streaming
const PBKDF2_ITERS: u32 = 60_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudFolder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub color: String,
    pub linked_peer_id: Option<i64>,
    pub is_tg_group: bool,
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudFileItem {
    pub id: String,
    pub folder_id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub peer_id: i64,
    pub msg_ids: Vec<i32>,
    pub encrypted: bool,
    pub is_split: bool,
    pub part_count: usize,
    pub sha256: String,
    pub created_at: u64,
    pub starred: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudDriveState {
    pub folders: Vec<CloudFolder>,
    pub files: Vec<CloudFileItem>,
}

impl Default for CloudDriveState {
    fn default() -> Self {
        Self {
            folders: vec![CloudFolder {
                id: "root".to_string(),
                name: "My Cloud Drive".to_string(),
                parent_id: None,
                color: "#3b82f6".to_string(),
                linked_peer_id: None,
                is_tg_group: false,
                created_at: now_secs(),
            }],
            files: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SplitPartRef {
    pub index: usize,
    pub msg_id: i32,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SplitManifest {
    pub format: String,
    pub name: String,
    pub mime: String,
    pub total_size: u64,
    pub sha256: String,
    pub encrypted: bool,
    pub peer_id: i64,
    pub parts: Vec<SplitPartRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StarEntry {
    pub key: String, // "tg:{peer_id}:{msg_id}" or "drive:{file_id}"
    pub source: String,
    pub peer_id: i64,
    pub msg_id: i32,
    pub drive_id: String,
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub date: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FaceGroup {
    pub id: String,
    pub name: String,
    pub cover_path: String,
    pub photo_paths: Vec<String>,
    pub centroid: Vec<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct FacesIndex {
    pub scanned_paths: HashSet<String>,
    pub groups: Vec<FaceGroup>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DetectedFaceInput {
    pub path: String,
    pub vec: Vec<f32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ZipEntryInfo {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
}

pub struct DriveEngine {
    config: Arc<ConfigStore>,
    tg: Arc<TelegramManager>,
    drive_state: RwLock<CloudDriveState>,
    stars: RwLock<HashMap<String, StarEntry>>,
    faces: RwLock<FacesIndex>,
    vault_password: AsyncRwLock<Option<String>>,
}

impl DriveEngine {
    pub fn new(config: Arc<ConfigStore>, tg: Arc<TelegramManager>) -> Arc<Self> {
        let mut drive_state: CloudDriveState = fs::read(&config.paths.drive_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if !drive_state.folders.iter().any(|f| f.id == "root") {
            drive_state.folders.insert(0, CloudDriveState::default().folders.remove(0));
        }
        let stars_vec: Vec<StarEntry> = fs::read(&config.paths.stars_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut stars = HashMap::new();
        for s in stars_vec {
            stars.insert(s.key.clone(), s);
        }
        let faces: FacesIndex = fs::read(&config.paths.faces_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();

        Arc::new(Self {
            config,
            tg,
            drive_state: RwLock::new(drive_state),
            stars: RwLock::new(stars),
            faces: RwLock::new(faces),
            vault_password: AsyncRwLock::new(None),
        })
    }

    fn save_drive(&self) -> Result<(), String> {
        let snap = self.drive_state.read().unwrap().clone();
        let bytes = serde_json::to_vec_pretty(&snap).map_err(|e| format!("{e}"))?;
        atomic_write(&self.config.paths.drive_path, &bytes).map_err(|e| format!("{e}"))
    }

    fn save_stars(&self) -> Result<(), String> {
        let snap: Vec<StarEntry> = self.stars.read().unwrap().values().cloned().collect();
        let bytes = serde_json::to_vec_pretty(&snap).map_err(|e| format!("{e}"))?;
        atomic_write(&self.config.paths.stars_path, &bytes).map_err(|e| format!("{e}"))
    }

    fn save_faces(&self) -> Result<(), String> {
        let snap = self.faces.read().unwrap().clone();
        let bytes = serde_json::to_vec(&snap).map_err(|e| format!("{e}"))?;
        atomic_write(&self.config.paths.faces_path, &bytes).map_err(|e| format!("{e}"))
    }

    // ---------- CLOUD FOLDERS ----------

    pub fn list_folder(&self, folder_id: &str, vault_mode: bool, search: &str) -> serde_json::Value {
        let st = self.drive_state.read().unwrap();
        let q = search.trim().to_ascii_lowercase();
        let current = st
            .folders
            .iter()
            .find(|f| f.id == folder_id)
            .cloned()
            .unwrap_or_else(|| st.folders[0].clone());

        let mut breadcrumbs = Vec::new();
        if !vault_mode {
            let mut cur_opt = Some(current.clone());
            let mut depth = 0;
            while let Some(c) = cur_opt {
                breadcrumbs.push(serde_json::json!({ "id": c.id, "name": c.name, "color": c.color }));
                depth += 1;
                if depth > 12 {
                    break;
                }
                cur_opt = c
                    .parent_id
                    .as_ref()
                    .and_then(|pid| st.folders.iter().find(|f| &f.id == pid).cloned());
            }
            breadcrumbs.reverse();
        }

        let subfolders: Vec<CloudFolder> = if vault_mode {
            Vec::new()
        } else {
            st.folders
                .iter()
                .filter(|f| {
                    if q.is_empty() {
                        f.parent_id.as_deref() == Some(current.id.as_str())
                    } else {
                        f.id != "root" && f.name.to_ascii_lowercase().contains(&q)
                    }
                })
                .cloned()
                .collect()
        };

        let mut files: Vec<CloudFileItem> = st
            .files
            .iter()
            .filter(|file| {
                if vault_mode {
                    if !file.encrypted {
                        return false;
                    }
                } else if file.encrypted {
                    return false;
                }
                if q.is_empty() {
                    vault_mode || file.folder_id == current.id
                } else {
                    file.name.to_ascii_lowercase().contains(&q)
                }
            })
            .cloned()
            .collect();
        files.sort_by(|a, b| b.created_at.cmp(&a.created_at));

        serde_json::json!({
            "folder": current,
            "breadcrumbs": breadcrumbs,
            "subfolders": subfolders,
            "files": files,
            "all_folders": st.folders,
        })
    }

    pub async fn create_folder(
        &self,
        name: &str,
        parent_id: Option<String>,
        color: &str,
        create_tg_group: bool,
    ) -> Result<CloudFolder, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Folder name cannot be empty".to_string());
        }
        let col = if color.trim().is_empty() {
            "#3b82f6".to_string()
        } else {
            color.trim().to_string()
        };

        let linked_peer = if create_tg_group {
            let dlg = self.tg.create_private_folder_chat(clean).await?;
            Some(dlg.id)
        } else {
            None
        };

        let folder = CloudFolder {
            id: format!("fld_{}_{}", now_secs(), rand_hex(4)),
            name: clean.to_string(),
            parent_id: Some(parent_id.filter(|p| !p.is_empty()).unwrap_or_else(|| "root".to_string())),
            color: col,
            linked_peer_id: linked_peer,
            is_tg_group: create_tg_group,
            created_at: now_secs(),
        };

        {
            let mut st = self.drive_state.write().unwrap();
            st.folders.push(folder.clone());
        }
        self.save_drive()?;
        self.config
            .add_log("INFO", format!("Created cloud folder '{}'", folder.name));
        Ok(folder)
    }

    pub fn link_chat_folder(
        &self,
        peer_id: i64,
        name: &str,
        color: &str,
    ) -> Result<CloudFolder, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Folder name cannot be empty".to_string());
        }
        let folder = CloudFolder {
            id: format!("fld_{}_{}", now_secs(), rand_hex(4)),
            name: clean.to_string(),
            parent_id: Some("root".to_string()),
            color: if color.trim().is_empty() { "#8b5cf6".to_string() } else { color.trim().to_string() },
            linked_peer_id: Some(peer_id),
            is_tg_group: false,
            created_at: now_secs(),
        };
        {
            let mut st = self.drive_state.write().unwrap();
            if let Some(existing) = st.folders.iter_mut().find(|f| f.linked_peer_id == Some(peer_id)) {
                existing.name = folder.name.clone();
                existing.color = folder.color.clone();
                let out = existing.clone();
                drop(st);
                self.save_drive()?;
                return Ok(out);
            }
            st.folders.push(folder.clone());
        }
        self.save_drive()?;
        Ok(folder)
    }

    pub fn update_folder(&self, id: &str, name: Option<String>, color: Option<String>) -> Result<CloudFolder, String> {
        if id == "root" {
            return Err("Root folder cannot be modified".to_string());
        }
        let updated = {
            let mut st = self.drive_state.write().unwrap();
            let f = st
                .folders
                .iter_mut()
                .find(|f| f.id == id)
                .ok_or_else(|| "Folder not found".to_string())?;
            if let Some(n) = name {
                if !n.trim().is_empty() {
                    f.name = n.trim().to_string();
                }
            }
            if let Some(c) = color {
                if !c.trim().is_empty() {
                    f.color = c.trim().to_string();
                }
            }
            f.clone()
        };
        self.save_drive()?;
        Ok(updated)
    }

    pub fn delete_folder(&self, id: &str) -> Result<(), String> {
        if id == "root" {
            return Err("Cannot delete root folder".to_string());
        }
        {
            let mut st = self.drive_state.write().unwrap();
            st.folders.retain(|f| f.id != id && f.parent_id.as_deref() != Some(id));
            for file in &mut st.files {
                if file.folder_id == id {
                    file.folder_id = "root".to_string();
                }
            }
        }
        self.save_drive()
    }

    pub fn move_file(&self, file_id: &str, target_folder_id: &str) -> Result<(), String> {
        {
            let mut st = self.drive_state.write().unwrap();
            if !st.folders.iter().any(|f| f.id == target_folder_id) {
                return Err("Destination folder not found".to_string());
            }
            let file = st
                .files
                .iter_mut()
                .find(|f| f.id == file_id)
                .ok_or_else(|| "File not found".to_string())?;
            file.folder_id = target_folder_id.to_string();
        }
        self.save_drive()
    }

    pub fn delete_drive_file(&self, file_id: &str) -> Result<(), String> {
        {
            let mut st = self.drive_state.write().unwrap();
            st.files.retain(|f| f.id != file_id);
        }
        self.save_drive()
    }

    fn resolve_target_peer_for_folder(&self, folder_id: &str) -> Option<i64> {
        let st = self.drive_state.read().unwrap();
        let mut cur = st.folders.iter().find(|f| f.id == folder_id).cloned();
        let mut hops = 0;
        while let Some(f) = cur {
            if let Some(pid) = f.linked_peer_id {
                return Some(pid);
            }
            hops += 1;
            if hops > 10 {
                break;
            }
            cur = f
                .parent_id
                .as_ref()
                .and_then(|pid| st.folders.iter().find(|x| &x.id == pid).cloned());
        }
        self.config.get_config().backup_chat_id
    }

    // ---------- PRIVATE VAULT CRYPTO (AES-256-GCM + PBKDF2) ----------

    pub async fn vault_status(&self) -> serde_json::Value {
        let cfg = self.config.get_config();
        let has_pass = !cfg.vault_verifier_hex.is_empty();
        let unlocked = self.vault_password.read().await.is_some();
        let count = self
            .drive_state
            .read()
            .unwrap()
            .files
            .iter()
            .filter(|f| f.encrypted)
            .count();
        serde_json::json!({
            "has_password": has_pass,
            "unlocked": unlocked,
            "item_count": count,
        })
    }

    pub async fn unlock_vault(&self, password: &str) -> Result<bool, String> {
        if password.len() < 4 {
            return Err("Vault password must be at least 4 characters".to_string());
        }
        let mut cfg = self.config.get_config();
        if cfg.vault_verifier_hex.is_empty() {
            let mut salt = [0u8; 16];
            rand::rng().fill_bytes(&mut salt);
            let derived = derive_vault_key(password, &salt);
            let check = Sha256::digest(derived);
            cfg.vault_verifier_hex = format!("{}:{}", hex::encode(salt), hex::encode(check));
            self.config
                .save_config(cfg)
                .map_err(|e| format!("Failed saving vault verifier: {e}"))?;
        } else {
            let parts: Vec<&str> = cfg.vault_verifier_hex.split(':').collect();
            if parts.len() != 2 {
                return Err("Invalid vault verifier".to_string());
            }
            let salt_vec = hex::decode(parts[0]).map_err(|_| "Corrupt vault salt".to_string())?;
            if salt_vec.len() != 16 {
                return Err("Invalid salt size".to_string());
            }
            let mut salt = [0u8; 16];
            salt.copy_from_slice(&salt_vec);
            let derived = derive_vault_key(password, &salt);
            let check_hex = hex::encode(Sha256::digest(derived));
            if check_hex != parts[1] {
                return Err("Incorrect Private Vault password".to_string());
            }
        }
        *self.vault_password.write().await = Some(password.to_string());
        Ok(true)
    }

    pub async fn lock_vault(&self) {
        *self.vault_password.write().await = None;
    }

    pub async fn sync_drive_index_to_saved(&self) -> Result<i32, String> {
        let saved_id = self.tg.get_saved_peer_id().await?;
        self.save_drive()?;
        self.tg
            .upload_file_with_caption(
                saved_id,
                &self.config.paths.drive_path,
                "TeleVault_CloudDrive_Index.json",
                "application/json",
                "TeleVault Cloud Folders & Drive Index backup",
                false,
            )
            .await
    }

    // ---------- UPLOAD TO DRIVE / VAULT WITH AUTO-SPLIT ----------

    pub async fn upload_to_drive(
        &self,
        src_path: &Path,
        orig_name: &str,
        orig_mime: &str,
        folder_id: &str,
        encrypt_vault: bool,
        split_limit_mb_override: Option<u64>,
    ) -> Result<CloudFileItem, String> {
        let meta = tokio::fs::metadata(src_path)
            .await
            .map_err(|e| format!("Source file missing: {e}"))?;
        let orig_size = meta.len();
        if orig_size == 0 {
            return Err("File is empty (0 bytes)".to_string());
        }

        let target_peer = match self.resolve_target_peer_for_folder(folder_id) {
            Some(pid) => pid,
            None => self.tg.get_saved_peer_id().await?,
        };

        let effective_mime = if orig_mime.trim().is_empty() {
            mime_from_filename(orig_name).to_string()
        } else {
            orig_mime.trim().to_string()
        };

        // Optional client-side AES-256-GCM encryption into temp file
        let mut temp_encrypted: Option<PathBuf> = None;
        let (upload_src_path, upload_display_name, upload_mime): (PathBuf, String, String) =
            if encrypt_vault {
                let pass = self
                    .vault_password
                    .read()
                    .await
                    .clone()
                    .ok_or_else(|| "Private Vault is locked. Unlock it first.".to_string())?;
                let enc_path = self
                    .config
                    .paths
                    .file_cache_dir
                    .join(format!("vault_up_{}_{}.tvenc", now_secs(), rand_hex(4)));
                let src_clone = src_path.to_path_buf();
                let enc_clone = enc_path.clone();
                let name_clone = orig_name.to_string();
                let mime_clone = effective_mime.clone();
                tokio::task::spawn_blocking(move || {
                    encrypt_file_aes256(&src_clone, &enc_clone, &pass, &name_clone, &mime_clone)
                })
                .await
                .map_err(|e| format!("{e}"))??;
                temp_encrypted = Some(enc_path.clone());
                let obscured_name = format!("vault_{}_{}.tvenc", now_secs(), rand_hex(4));
                (enc_path, obscured_name, "application/octet-stream".to_string())
            } else {
                (src_path.to_path_buf(), orig_name.to_string(), effective_mime.clone())
            };

        let payload_size = tokio::fs::metadata(&upload_src_path)
            .await
            .map(|m| m.len())
            .unwrap_or(orig_size);

        let cfg = self.config.get_config();
        let split_mb = split_limit_mb_override
            .unwrap_or(cfg.split_threshold_mb)
            .max(1);
        let split_bytes = split_mb * 1024 * 1024;

        let upload_res: Result<(Vec<i32>, bool, String), String> = if payload_size > split_bytes {
            // Automatic Large File Split!
            let total_parts = ((payload_size + split_bytes - 1) / split_bytes) as usize;
            let mut msg_ids = Vec::with_capacity(total_parts + 1);
            let mut part_refs = Vec::with_capacity(total_parts);
            let mut hasher = Sha256::new();
            let mut offset = 0u64;

            for idx in 0..total_parts {
                let chunk_len = (payload_size - offset).min(split_bytes);
                let part_path = self.config.paths.file_cache_dir.join(format!(
                    "part_{}_{}.part{:03}",
                    now_secs(),
                    rand_hex(3),
                    idx + 1
                ));
                let src_p = upload_src_path.clone();
                let dst_p = part_path.clone();
                let part_hash_res = tokio::task::spawn_blocking(move || {
                    slice_file_segment(&src_p, &dst_p, offset, chunk_len)
                })
                .await
                .map_err(|e| format!("{e}"))?;

                let seg_sha = match part_hash_res {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                        return Err(e);
                    }
                };
                hasher.update(&seg_sha);

                let part_name = format!("{}.part{:03}", upload_display_name, idx + 1);
                let caption = format!(
                    "TeleVault Split Part {}/{} • {}",
                    idx + 1,
                    total_parts,
                    upload_display_name
                );
                let send_res = self
                    .tg
                    .upload_file_with_caption(
                        target_peer,
                        &part_path,
                        &part_name,
                        "application/octet-stream",
                        &caption,
                        false,
                    )
                    .await;
                let _ = tokio::fs::remove_file(&part_path).await;

                let msg_id = send_res?;
                msg_ids.push(msg_id);
                part_refs.push(SplitPartRef {
                    index: idx + 1,
                    msg_id,
                    size: chunk_len,
                });
                offset += chunk_len;
            }

            let combined_sha = hex::encode(hasher.finalize());
            let manifest = SplitManifest {
                format: "TVSPLIT1".to_string(),
                name: orig_name.to_string(),
                mime: effective_mime.clone(),
                total_size: orig_size,
                sha256: combined_sha.clone(),
                encrypted: encrypt_vault,
                peer_id: target_peer,
                parts: part_refs,
            };
            let man_path = self.config.paths.file_cache_dir.join(format!(
                "{}.tvmanifest.json",
                sanitize_filename(orig_name)
            ));
            let man_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("{e}"))?;
            let _ = tokio::fs::write(&man_path, &man_bytes).await;
            let _ = self
                .tg
                .upload_file_with_caption(
                    target_peer,
                    &man_path,
                    &format!("{}.tvmanifest.json", sanitize_filename(orig_name)),
                    "application/json",
                    &format!("TeleVault Multi-Part Manifest ({} parts)", total_parts),
                    false,
                )
                .await;
            let _ = tokio::fs::remove_file(&man_path).await;

            Ok((msg_ids, true, combined_sha))
        } else {
            let src_clone = upload_src_path.clone();
            let sha = tokio::task::spawn_blocking(move || sha256_file(&src_clone))
                .await
                .map_err(|e| format!("{e}"))??;
            let caption = if encrypt_vault {
                "TeleVault Private Vault (AES-256-GCM encrypted)".to_string()
            } else {
                String::new()
            };
            let msg_id = self
                .tg
                .upload_file_with_caption(
                    target_peer,
                    &upload_src_path,
                    &upload_display_name,
                    &upload_mime,
                    &caption,
                    false,
                )
                .await?;
            Ok((vec![msg_id], false, sha))
        };

        if let Some(p) = temp_encrypted {
            let _ = tokio::fs::remove_file(p).await;
        }

        let (msg_ids, is_split, sha256) = upload_res?;
        let item = CloudFileItem {
            id: format!("df_{}_{}", now_secs(), rand_hex(4)),
            folder_id: if encrypt_vault {
                "vault".to_string()
            } else {
                folder_id.to_string()
            },
            name: orig_name.to_string(),
            mime: effective_mime,
            size: orig_size,
            peer_id: target_peer,
            part_count: msg_ids.len(),
            msg_ids,
            encrypted: encrypt_vault,
            is_split,
            sha256,
            created_at: now_secs(),
            starred: false,
        };

        {
            let mut st = self.drive_state.write().unwrap();
            st.files.push(item.clone());
        }
        self.save_drive()?;

        if !encrypt_vault && cfg.upload_json_receipts && !orig_name.ends_with(".tvbackup.json") {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let src_for_hash = src_path.to_path_buf();
            let qh = tokio::task::spawn_blocking(move || {
                crate::backup::compute_quick_hash(&src_for_hash, orig_size)
            })
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
            let receipt = crate::backup::BackupFileReceipt {
                v: 1,
                app: "televault".to_string(),
                dedup_key: crate::backup::dedup_key(orig_name, orig_size, mtime),
                quick_hash: qh,
                name: orig_name.to_string(),
                size: orig_size,
                date_modified: mtime,
                kind: "drive".to_string(),
                mime: item.mime.clone(),
                folder: item.folder_id.clone(),
                device: self.config.device_model.clone(),
                target_msg_id: item.msg_ids.first().copied(),
                provider: "mtproto".to_string(),
                parts: item.part_count,
                uploaded_at: now_secs(),
            };
            if let Ok(json_bytes) = serde_json::to_vec_pretty(&receipt) {
                let rcpt_tmp = self.config.paths.file_cache_dir.join(format!(
                    "drv_rcpt_{}_{}.tvbackup.json",
                    now_secs(),
                    rand_hex(4)
                ));
                if tokio::fs::write(&rcpt_tmp, &json_bytes).await.is_ok() {
                    let rcpt_name = format!("{orig_name}.tvbackup.json");
                    let _ = self
                        .tg
                        .upload_file_with_caption(
                            target_peer,
                            &rcpt_tmp,
                            &rcpt_name,
                            "application/json",
                            "",
                            false,
                        )
                        .await;
                    let _ = tokio::fs::remove_file(&rcpt_tmp).await;
                }
            }
        }

        self.config.add_log(
            "INFO",
            format!(
                "Uploaded '{}' to {} ({} part(s){})",
                item.name,
                if item.encrypted { "Private Vault" } else { "Cloud Drive" },
                item.part_count,
                if item.encrypted { ", AES-256" } else { "" }
            ),
        );
        Ok(item)
    }

    pub async fn ensure_subfolder(&self, name: &str, parent_id: &str) -> Result<CloudFolder, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Empty folder name".to_string());
        }
        {
            let st = self.drive_state.read().unwrap();
            if let Some(found) = st.folders.iter().find(|f| {
                f.parent_id.as_deref() == Some(parent_id) && f.name.eq_ignore_ascii_case(clean)
            }) {
                return Ok(found.clone());
            }
        }
        let palette = ["#3b82f6", "#10b981", "#f59e0b", "#ec4899", "#8b5cf6", "#06b6d4"];
        let col = palette[(clean.len() + now_secs() as usize) % palette.len()];
        self.create_folder(clean, Some(parent_id.to_string()), col, false)
            .await
    }

    /// Recursively uploads any mix of multiple local files and nested folders dropped onto Desktop/Web.
    pub async fn upload_dropped_paths(
        &self,
        paths: Vec<PathBuf>,
        target_folder_id: &str,
        encrypt_vault: bool,
    ) -> Result<(usize, usize), String> {
        let mut queue: Vec<(PathBuf, String)> = paths
            .into_iter()
            .map(|p| (p, target_folder_id.to_string()))
            .collect();
        let mut uploaded_files = 0usize;
        let mut created_folders = 0usize;

        while let Some((cur_path, folder_id)) = queue.pop() {
            if cur_path.is_dir() {
                if encrypt_vault {
                    // Vault stores flat encrypted items: flatten directory files directly into Vault
                    if let Ok(rd) = fs::read_dir(&cur_path) {
                        for entry in rd.flatten() {
                            queue.push((entry.path(), "vault".to_string()));
                        }
                    }
                } else {
                    let dir_name = cur_path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Folder".to_string());
                    let fld = self.ensure_subfolder(&dir_name, &folder_id).await?;
                    created_folders += 1;
                    if let Ok(rd) = fs::read_dir(&cur_path) {
                        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                        children.sort();
                        for child in children.into_iter().rev() {
                            queue.push((child, fld.id.clone()));
                        }
                    }
                }
            } else if cur_path.is_file() {
                let name = cur_path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file.bin".to_string());
                let mime = mime_from_filename(&name).to_string();
                let meta_len = tokio::fs::metadata(&cur_path).await.map(|m| m.len()).unwrap_or(0);
                if meta_len == 0 {
                    continue;
                }
                if !encrypt_vault {
                    let already_in_folder = {
                        let st = self.drive_state.read().unwrap();
                        st.files.iter().any(|f| {
                            !f.encrypted
                                && f.folder_id == folder_id
                                && f.name == name
                                && f.size == meta_len
                        })
                    };
                    if already_in_folder {
                        continue;
                    }
                }
                self.upload_to_drive(&cur_path, &name, &mime, &folder_id, encrypt_vault, None)
                    .await?;
                uploaded_files += 1;
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
        }
        Ok((uploaded_files, created_folders))
    }

    pub fn get_drive_file(&self, file_id: &str) -> Option<CloudFileItem> {
        self.drive_state
            .read()
            .unwrap()
            .files
            .iter()
            .find(|f| f.id == file_id)
            .cloned()
    }

    /// Downloads (and joins split parts + decrypts AES-256 if needed) into a cached playable/savable file.
    pub async fn materialize_drive_file(&self, file_id: &str) -> Result<(PathBuf, CloudFileItem), String> {
        let item = self
            .get_drive_file(file_id)
            .ok_or_else(|| "Cloud file not found".to_string())?;

        if item.encrypted && self.vault_password.read().await.is_none() {
            return Err("Private Vault is locked. Unlock it first.".to_string());
        }

        let safe_name = sanitize_filename(&item.name);
        let ready_path = self
            .config
            .paths
            .file_cache_dir
            .join(format!("drive_{}_{}", item.id, safe_name));
        if let Ok(meta) = tokio::fs::metadata(&ready_path).await {
            if meta.len() == item.size && meta.len() > 0 {
                return Ok((ready_path, item));
            }
        }

        let raw_assembled = self
            .config
            .paths
            .file_cache_dir
            .join(format!("raw_{}_{}.tmp", item.id, rand_hex(3)));

        if item.msg_ids.is_empty() {
            return Err("No Telegram message parts recorded for this file".to_string());
        }

        if item.msg_ids.len() == 1 {
            self.tg
                .download_message_to_path(item.peer_id, item.msg_ids[0], &raw_assembled)
                .await?;
        } else {
            // Sequential download + join
            let _ = tokio::fs::remove_file(&raw_assembled).await;
            for (idx, msg_id) in item.msg_ids.iter().enumerate() {
                let part_tmp = self
                    .config
                    .paths
                    .file_cache_dir
                    .join(format!("dlpart_{}_{}_{}", item.id, idx, rand_hex(2)));
                self.tg
                    .download_message_to_path(item.peer_id, *msg_id, &part_tmp)
                    .await?;
                let dst = raw_assembled.clone();
                let src = part_tmp.clone();
                tokio::task::spawn_blocking(move || append_file(&src, &dst))
                    .await
                    .map_err(|e| format!("{e}"))??;
                let _ = tokio::fs::remove_file(&part_tmp).await;
            }
        }

        if item.encrypted {
            let pass = self
                .vault_password
                .read()
                .await
                .clone()
                .ok_or_else(|| "Private Vault is locked".to_string())?;
            let src = raw_assembled.clone();
            let dst = ready_path.clone();
            let dec_res = tokio::task::spawn_blocking(move || decrypt_file_aes256(&src, &dst, &pass))
                .await
                .map_err(|e| format!("{e}"))?;
            let _ = tokio::fs::remove_file(&raw_assembled).await;
            dec_res?;
        } else {
            let _ = tokio::fs::rename(&raw_assembled, &ready_path).await;
        }

        Ok((ready_path, item))
    }

    // ---------- STARS / FAVORITES ----------

    pub fn list_stars(&self) -> Vec<StarEntry> {
        let mut out: Vec<StarEntry> = self.stars.read().unwrap().values().cloned().collect();
        out.sort_by(|a, b| b.date.cmp(&a.date));
        out
    }

    pub fn toggle_star(&self, entry: StarEntry) -> Result<bool, String> {
        let is_starred = {
            let mut st = self.stars.write().unwrap();
            if st.contains_key(&entry.key) {
                st.remove(&entry.key);
                false
            } else {
                st.insert(entry.key.clone(), entry.clone());
                true
            }
        };
        if !entry.drive_id.is_empty() {
            let mut dst = self.drive_state.write().unwrap();
            if let Some(df) = dst.files.iter_mut().find(|f| f.id == entry.drive_id) {
                df.starred = is_starred;
            }
            drop(dst);
            let _ = self.save_drive();
        }
        self.save_stars()?;
        Ok(is_starred)
    }

    pub fn starred_keys(&self) -> HashSet<String> {
        self.stars.read().unwrap().keys().cloned().collect()
    }

    // ---------- ON-DEVICE FACE GROUPING ----------

    pub fn get_face_groups(&self) -> Vec<FaceGroup> {
        self.faces.read().unwrap().groups.clone()
    }

    pub fn rename_face_group(&self, id: &str, new_name: &str) -> Result<(), String> {
        let clean = new_name.trim();
        if clean.is_empty() {
            return Err("Name cannot be empty".to_string());
        }
        {
            let mut idx = self.faces.write().unwrap();
            let grp = idx
                .groups
                .iter_mut()
                .find(|g| g.id == id)
                .ok_or_else(|| "Face group not found".to_string())?;
            grp.name = clean.to_string();
        }
        self.save_faces()
    }

    pub fn merge_detected_faces(&self, detections: Vec<DetectedFaceInput>, clear_first: bool) -> Result<Vec<FaceGroup>, String> {
        {
            let mut idx = self.faces.write().unwrap();
            if clear_first {
                idx.scanned_paths.clear();
                idx.groups.clear();
            }
            for det in detections {
                if det.vec.is_empty() || det.path.is_empty() {
                    continue;
                }
                idx.scanned_paths.insert(det.path.clone());
                let norm = normalize_vec(&det.vec);
                let mut best_i: Option<usize> = None;
                let mut best_sim = 0.87f32;
                for (i, grp) in idx.groups.iter().enumerate() {
                    let sim = cosine_sim(&grp.centroid, &norm);
                    if sim >= best_sim {
                        best_sim = sim;
                        best_i = Some(i);
                    }
                }
                if let Some(i) = best_i {
                    let grp = &mut idx.groups[i];
                    if !grp.photo_paths.contains(&det.path) {
                        let n = grp.photo_paths.len() as f32;
                        for (c, v) in grp.centroid.iter_mut().zip(norm.iter()) {
                            *c = (*c * n + *v) / (n + 1.0);
                        }
                        grp.centroid = normalize_vec(&grp.centroid);
                        grp.photo_paths.push(det.path);
                    }
                } else {
                    let num = idx.groups.len() + 1;
                    idx.groups.push(FaceGroup {
                        id: format!("person_{}_{}", now_secs(), num),
                        name: format!("Person {}", num),
                        cover_path: det.path.clone(),
                        photo_paths: vec![det.path],
                        centroid: norm,
                    });
                }
            }
            idx.groups
                .sort_by(|a, b| b.photo_paths.len().cmp(&a.photo_paths.len()));
        }
        self.save_faces()?;
        Ok(self.get_face_groups())
    }

    pub fn scanned_face_paths(&self) -> HashSet<String> {
        self.faces.read().unwrap().scanned_paths.clone()
    }
}

// ---------- STANDALONE HELPERS (CRYPTO / SPLIT / ZIP) ----------

fn derive_vault_key(password: &str, salt: &[u8; 16]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, PBKDF2_ITERS, &mut key);
    key
}

fn chunk_nonce(base: &[u8; 12], index: u32) -> [u8; 12] {
    let mut out = *base;
    let idx_bytes = index.to_le_bytes();
    for i in 0..4 {
        out[8 + i] ^= idx_bytes[i];
    }
    out
}

pub fn encrypt_file_aes256(
    src: &Path,
    dst: &Path,
    password: &str,
    orig_name: &str,
    orig_mime: &str,
) -> Result<(), String> {
    let mut in_file = File::open(src).map_err(|e| format!("Open source failed: {e}"))?;
    let orig_size = in_file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut out_file = File::create(dst).map_err(|e| format!("Create encrypted file failed: {e}"))?;

    let mut salt = [0u8; 16];
    let mut base_nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut base_nonce);

    let key_bytes = derive_vault_key(password, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| "Cipher init failed".to_string())?;

    out_file.write_all(VAULT_MAGIC).map_err(|e| format!("{e}"))?;
    out_file.write_all(&salt).map_err(|e| format!("{e}"))?;
    out_file.write_all(&base_nonce).map_err(|e| format!("{e}"))?;

    let meta_json = serde_json::json!({
        "name": orig_name,
        "mime": orig_mime,
        "size": orig_size,
    })
    .to_string();
    let nonce0 = chunk_nonce(&base_nonce, 0);
    let enc_meta = cipher
        .encrypt(
            Nonce::from_slice(&nonce0),
            Payload {
                msg: meta_json.as_bytes(),
                aad: &0u32.to_le_bytes(),
            },
        )
        .map_err(|_| "Encrypt header failed".to_string())?;
    out_file
        .write_all(&(enc_meta.len() as u32).to_le_bytes())
        .map_err(|e| format!("{e}"))?;
    out_file.write_all(&enc_meta).map_err(|e| format!("{e}"))?;

    let mut buf = vec![0u8; VAULT_CHUNK_SIZE];
    let mut chunk_idx = 1u32;
    loop {
        let n = read_full_or_eof(&mut in_file, &mut buf).map_err(|e| format!("{e}"))?;
        if n == 0 {
            break;
        }
        let n_nonce = chunk_nonce(&base_nonce, chunk_idx);
        let enc = cipher
            .encrypt(
                Nonce::from_slice(&n_nonce),
                Payload {
                    msg: &buf[..n],
                    aad: &chunk_idx.to_le_bytes(),
                },
            )
            .map_err(|_| "Encrypt chunk failed".to_string())?;
        out_file
            .write_all(&(enc.len() as u32).to_le_bytes())
            .map_err(|e| format!("{e}"))?;
        out_file.write_all(&enc).map_err(|e| format!("{e}"))?;
        chunk_idx += 1;
    }
    out_file.flush().map_err(|e| format!("{e}"))?;
    Ok(())
}

pub fn decrypt_file_aes256(src: &Path, dst: &Path, password: &str) -> Result<(), String> {
    let mut in_file = File::open(src).map_err(|e| format!("Open vault blob failed: {e}"))?;
    let mut magic = [0u8; 8];
    in_file
        .read_exact(&mut magic)
        .map_err(|_| "Corrupt encrypted file header".to_string())?;
    if &magic != VAULT_MAGIC {
        return Err("Unsupported encryption format".to_string());
    }

    let mut salt = [0u8; 16];
    let mut base_nonce = [0u8; 12];
    in_file.read_exact(&mut salt).map_err(|e| format!("{e}"))?;
    in_file
        .read_exact(&mut base_nonce)
        .map_err(|e| format!("{e}"))?;

    let key_bytes = derive_vault_key(password, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| "Cipher init failed".to_string())?;

    // Header chunk (index 0)
    let mut len_buf = [0u8; 4];
    in_file.read_exact(&mut len_buf).map_err(|e| format!("{e}"))?;
    let meta_len = u32::from_le_bytes(len_buf) as usize;
    if meta_len > 1024 * 1024 {
        return Err("Corrupt vault header length".to_string());
    }
    let mut meta_enc = vec![0u8; meta_len];
    in_file.read_exact(&mut meta_enc).map_err(|e| format!("{e}"))?;
    let nonce0 = chunk_nonce(&base_nonce, 0);
    cipher
        .decrypt(
            Nonce::from_slice(&nonce0),
            Payload {
                msg: &meta_enc,
                aad: &0u32.to_le_bytes(),
            },
        )
        .map_err(|_| "Incorrect Vault password or corrupted file".to_string())?;

    let tmp_dst = dst.with_extension("dec.tmp");
    let mut out_file = File::create(&tmp_dst).map_err(|e| format!("{e}"))?;
    let mut chunk_idx = 1u32;
    while in_file.read_exact(&mut len_buf).is_ok() {
        let clen = u32::from_le_bytes(len_buf) as usize;
        if clen > VAULT_CHUNK_SIZE + 1024 {
            let _ = fs::remove_file(&tmp_dst);
            return Err("Corrupt encrypted chunk size".to_string());
        }
        let mut cbuf = vec![0u8; clen];
        if in_file.read_exact(&mut cbuf).is_err() {
            let _ = fs::remove_file(&tmp_dst);
            return Err("Truncated encrypted file".to_string());
        }
        let cnonce = chunk_nonce(&base_nonce, chunk_idx);
        let plain = cipher
            .decrypt(
                Nonce::from_slice(&cnonce),
                Payload {
                    msg: &cbuf,
                    aad: &chunk_idx.to_le_bytes(),
                },
            )
            .map_err(|_| {
                let _ = fs::remove_file(&tmp_dst);
                "Vault decryption failed (wrong password or tampered chunk)".to_string()
            })?;
        out_file.write_all(&plain).map_err(|e| format!("{e}"))?;
        chunk_idx += 1;
    }
    out_file.flush().map_err(|e| format!("{e}"))?;
    drop(out_file);
    fs::rename(&tmp_dst, dst).map_err(|e| format!("{e}"))?;
    Ok(())
}

fn read_full_or_eof(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match f.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn slice_file_segment(src: &Path, dst: &Path, offset: u64, len: u64) -> Result<Vec<u8>, String> {
    use std::io::Seek;
    let mut in_f = File::open(src).map_err(|e| format!("{e}"))?;
    in_f.seek(std::io::SeekFrom::Start(offset))
        .map_err(|e| format!("{e}"))?;
    let mut out_f = File::create(dst).map_err(|e| format!("{e}"))?;
    let mut remaining = len;
    let mut buf = vec![0u8; 256 * 1024];
    let mut hasher = Sha256::new();
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = in_f.read(&mut buf[..want]).map_err(|e| format!("{e}"))?;
        if n == 0 {
            break;
        }
        out_f.write_all(&buf[..n]).map_err(|e| format!("{e}"))?;
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    out_f.flush().map_err(|e| format!("{e}"))?;
    Ok(hasher.finalize().to_vec())
}

fn append_file(src: &Path, dst: &Path) -> Result<(), String> {
    let mut in_f = File::open(src).map_err(|e| format!("{e}"))?;
    let mut out_f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dst)
        .map_err(|e| format!("{e}"))?;
    std::io::copy(&mut in_f, &mut out_f).map_err(|e| format!("{e}"))?;
    out_f.flush().map_err(|e| format!("{e}"))?;
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn partial_file_hash(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 65536];
    let n = f.read(&mut buf).map_err(|e| format!("{e}"))?;
    hasher.update(&buf[..n]);
    Ok(hex::encode(hasher.finalize()))
}

pub fn list_zip_entries(zip_path: &Path) -> Result<Vec<ZipEntryInfo>, String> {
    let f = File::open(zip_path).map_err(|e| format!("Cannot open ZIP: {e}"))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    let mut entries = Vec::with_capacity(archive.len().min(500));
    for i in 0..archive.len().min(500) {
        if let Ok(file) = archive.by_index(i) {
            entries.push(ZipEntryInfo {
                name: file.name().to_string(),
                size: file.size(),
                compressed_size: file.compressed_size(),
                is_dir: file.is_dir(),
            });
        }
    }
    Ok(entries)
}

pub fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<usize, String> {
    let f = File::open(zip_path).map_err(|e| format!("Cannot open ZIP: {e}"))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    fs::create_dir_all(dest_dir).map_err(|e| format!("{e}"))?;
    let mut extracted = 0usize;

    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| format!("{e}"))?;
        let Some(rel_path) = file.enclosed_name() else {
            continue; // Prevent Zip Slip path traversal
        };
        let out_path = dest_dir.join(rel_path);
        if file.is_dir() {
            let _ = fs::create_dir_all(&out_path);
        } else {
            if let Some(p) = out_path.parent() {
                let _ = fs::create_dir_all(p);
            }
            let mut out_f = File::create(&out_path).map_err(|e| format!("{e}"))?;
            std::io::copy(&mut file, &mut out_f).map_err(|e| format!("{e}"))?;
            extracted += 1;
        }
    }
    Ok(extracted)
}

pub fn create_zip(sources: &[PathBuf], out_zip: &Path) -> Result<usize, String> {
    if sources.is_empty() {
        return Err("No source files selected".to_string());
    }
    if let Some(p) = out_zip.parent() {
        let _ = fs::create_dir_all(p);
    }
    let out_f = File::create(out_zip).map_err(|e| format!("Cannot create ZIP: {e}"))?;
    let mut zip = ZipWriter::new(out_f);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut added = 0usize;

    for src in sources {
        if src.is_file() {
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("file_{added}"));
            zip.start_file(&name, options).map_err(|e| format!("{e}"))?;
            let mut f = File::open(src).map_err(|e| format!("{e}"))?;
            std::io::copy(&mut f, &mut zip).map_err(|e| format!("{e}"))?;
            added += 1;
        } else if src.is_dir() {
            let base = src.parent().unwrap_or(src);
            add_dir_to_zip(&mut zip, base, src, options, &mut added)?;
        }
    }
    zip.finish().map_err(|e| format!("{e}"))?;
    Ok(added)
}

fn add_dir_to_zip(
    zip: &mut ZipWriter<File>,
    base: &Path,
    dir: &Path,
    options: SimpleFileOptions,
    added: &mut usize,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(base).unwrap_or(&path);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            let _ = zip.add_directory(format!("{rel_str}/"), options);
            add_dir_to_zip(zip, base, &path, options, added)?;
        } else if path.is_file() {
            zip.start_file(&rel_str, options).map_err(|e| format!("{e}"))?;
            let mut f = File::open(&path).map_err(|e| format!("{e}"))?;
            std::io::copy(&mut f, zip).map_err(|e| format!("{e}"))?;
            *added += 1;
        }
    }
    Ok(())
}

fn sanitize_filename(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        "file.bin".to_string()
    } else {
        s
    }
}

fn rand_hex(bytes_len: usize) -> String {
    let mut b = vec![0u8; bytes_len];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

fn normalize_vec(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm <= 1e-6 {
        return v.to_vec();
    }
    v.iter().map(|x| x / norm).collect()
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}
