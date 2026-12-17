use crate::platform as android_bridge;
use crate::config::ConfigStore;
use crate::telegram::{classify_message_media, TelegramManager};
use grammers_client::media::{Downloadable, Media, PhotoSize};
use image::ImageFormat;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Semaphore;

pub struct ThumbEngine {
    config: Arc<ConfigStore>,
    tg: Arc<TelegramManager>,
    // Limit concurrent thumbnail generation for low-end RAM/CPU protection
    sem: Semaphore,
    video_sem: Semaphore,
}

impl ThumbEngine {
    pub fn new(config: Arc<ConfigStore>, tg: Arc<TelegramManager>) -> Arc<Self> {
        Arc::new(Self {
            config,
            tg,
            sem: Semaphore::new(4),
            video_sem: Semaphore::new(2),
        })
    }

    pub fn thumb_path(&self, peer_id: i64, msg_id: i32) -> PathBuf {
        self.config
            .paths
            .thumb_dir
            .join(format!("{}_{}.jpg", peer_id, msg_id))
    }

    pub fn file_cache_path(&self, peer_id: i64, msg_id: i32, file_name: &str) -> PathBuf {
        let safe_name: String = file_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.config
            .paths
            .file_cache_dir
            .join(format!("{}_{}_{}", peer_id, msg_id, safe_name))
    }

    pub async fn get_or_build_thumb(
        &self,
        peer_id: i64,
        msg_id: i32,
        local_port: u16,
        auth_token: &str,
    ) -> Result<Vec<u8>, String> {
        let path = self.thumb_path(peer_id, msg_id);
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }

        let _permit = self.sem.acquire().await.map_err(|e| format!("{e}"))?;
        // Double-check after acquiring semaphore
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }

        let msg = self.tg.get_message(peer_id, msg_id).await?;
        let item = classify_message_media(peer_id, &msg);
        let media = msg
            .media()
            .ok_or_else(|| "Message has no media".to_string())?;

        let thumb_bytes = match media {
            Media::Photo(photo) => {
                let chosen = pick_best_thumb(&photo.thumbs());
                if let Some(ps) = chosen {
                    download_photo_size(&self.tg, &ps).await?
                } else {
                    download_full_media_bytes(&self.tg, &photo).await?
                }
            }
            Media::Document(doc) => {
                let thumbs = doc.thumbs();
                if let Some(ps) = pick_best_thumb(&thumbs) {
                    download_photo_size(&self.tg, &ps).await?
                } else if let Some(ref info) = item {
                    if info.kind == "image" && info.size <= 20 * 1024 * 1024 {
                        // Document sent as raw image without server thumb: download & generate compact thumb in Rust!
                        let raw = download_full_media_bytes(&self.tg, &doc).await?;
                        let resized = tokio::task::spawn_blocking(move || resize_to_jpeg(&raw, 360))
                            .await
                            .map_err(|e| format!("{e}"))??;
                        resized
                    } else if info.kind == "video" {
                        // Video document without server thumb: use Android MediaMetadataRetriever over local HTTP Range stream!
                        let _vpermit = self
                            .video_sem
                            .acquire()
                            .await
                            .map_err(|e| format!("{e}"))?;
                        let url = format!(
                            "http://127.0.0.1:{}/api/media/{}/{}/stream?token={}",
                            local_port, peer_id, msg_id, auth_token
                        );
                        let tok = auth_token.to_string();
                        tokio::task::spawn_blocking(move || {
                            android_bridge::extract_video_thumbnail_from_url(&url, &tok)
                        })
                        .await
                        .map_err(|e| format!("{e}"))??
                    } else {
                        return Err("No thumbnail available".to_string());
                    }
                } else {
                    return Err("No thumbnail available".to_string());
                }
            }
            _ => return Err("Unsupported media for thumbnail".to_string()),
        };

        if !thumb_bytes.is_empty() {
            let _ = tokio::fs::write(&path, &thumb_bytes).await;
            self.enforce_cache_budget();
        }
        Ok(thumb_bytes)
    }

    pub fn cache_stats(&self) -> (u64, usize) {
        let mut total_bytes = 0u64;
        let mut count = 0usize;
        for dir in [&self.config.paths.thumb_dir, &self.config.paths.file_cache_dir] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            total_bytes += meta.len();
                            count += 1;
                        }
                    }
                }
            }
        }
        (total_bytes, count)
    }

    pub fn clear_cache(&self) -> u64 {
        let (before, _) = self.cache_stats();
        for dir in [&self.config.paths.thumb_dir, &self.config.paths.file_cache_dir] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        before
    }

    pub fn enforce_cache_budget(&self) {
        let max_bytes = self.config.get_config().max_cache_mb.max(20) * 1024 * 1024;
        let (total, _) = self.cache_stats();
        if total <= max_bytes {
            return;
        }
        let mut files = Vec::new();
        for dir in [&self.config.paths.thumb_dir, &self.config.paths.file_cache_dir] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            let mtime = meta.modified().ok();
                            files.push((entry.path(), meta.len(), mtime));
                        }
                    }
                }
            }
        }
        files.sort_by_key(|f| f.2);
        let mut current = total;
        for (path, len, _) in files {
            if current <= (max_bytes * 80) / 100 {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                current = current.saturating_sub(len);
            }
        }
    }
}

fn pick_best_thumb(thumbs: &[PhotoSize]) -> Option<PhotoSize> {
    // Prefer "m" (~320px), then "s" (~100px), then "x" (~800px), then Cached/Stripped
    let priority = ["m", "x", "s", "y"];
    for p in priority {
        if let Some(found) = thumbs.iter().find(|t| {
            t.photo_type() == p && !matches!(t, PhotoSize::Empty(_) | PhotoSize::Path(_))
        }) {
            return Some(found.clone());
        }
    }
    thumbs
        .iter()
        .find(|t| !matches!(t, PhotoSize::Empty(_) | PhotoSize::Path(_)))
        .cloned()
}

async fn download_photo_size(tg: &TelegramManager, ps: &PhotoSize) -> Result<Vec<u8>, String> {
    if let Some(data) = ps.to_data() {
        return Ok(data);
    }
    let client = tg.get_client().await?;
    let mut dl = client.iter_download(ps);
    let mut out = Vec::new();
    while let Some(chunk) = dl.next().await.map_err(|e| format!("thumb dl error: {e}"))? {
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn download_full_media_bytes<D: grammers_client::media::Downloadable>(
    tg: &TelegramManager,
    item: &D,
) -> Result<Vec<u8>, String> {
    let client = tg.get_client().await?;
    let mut dl = client.iter_download(item);
    let mut out = Vec::new();
    while let Some(chunk) = dl.next().await.map_err(|e| format!("media dl error: {e}"))? {
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn resize_to_jpeg(raw: &[u8], max_dim: u32) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(raw).map_err(|e| format!("image decode error: {e}"))?;
    let thumb = img.thumbnail(max_dim, max_dim);
    let mut buf = Cursor::new(Vec::new());
    thumb
        .write_to(&mut buf, ImageFormat::Jpeg)
        .map_err(|e| format!("jpeg encode error: {e}"))?;
    Ok(buf.into_inner())
}
