use crate::telegram::mime_from_filename;
use image::ImageFormat;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceMediaItem {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub date_modified: i64,
    pub kind: String, // "photo" | "video" | "audio" | "file"
    pub bucket: String,
    pub width: i32,
    pub height: i32,
    pub duration_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DevicePermissionState {
    pub has_media: bool,
    pub has_notifications: bool,
    pub has_all_files: bool,
    pub sdk_int: i32,
    pub wifi_connected: bool,
    pub local_ip: String,
    pub is_desktop: bool,
}

impl Default for DevicePermissionState {
    fn default() -> Self {
        Self {
            has_media: true,
            has_notifications: true,
            has_all_files: true,
            sdk_int: 34,
            wifi_connected: true,
            local_ip: get_local_ip(),
            is_desktop: true,
        }
    }
}

pub fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Users"))
}

pub fn win_library_folders() -> Vec<(String, PathBuf)> {
    let home = user_home();
    let names = ["Pictures", "Videos", "Music", "Documents", "Downloads", "Desktop"];
    names
        .into_iter()
        .filter_map(|n| {
            let p = home.join(n);
            if p.exists() && p.is_dir() {
                Some((n.to_string(), p))
            } else {
                None
            }
        })
        .collect()
}

fn classify_win_ext(ext: &str) -> (&'static str, &'static str) {
    match ext {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif" | "jfif" | "dng" => ("photo", "image"),
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "3gp" | "wmv" | "ts" => ("video", "video"),
        "mp3" | "m4a" | "m4b" | "ogg" | "opus" | "flac" | "wav" | "aac" | "wma" => ("audio", "audio"),
        "zip" | "7z" | "tar" | "gz" | "rar" => ("file", "archive"),
        "exe" | "msi" | "apk" => ("file", "apk"),
        _ => ("file", "file"),
    }
}

fn walk_win_media(
    dir: &Path,
    bucket: &str,
    include_photos: bool,
    include_videos: bool,
    include_audio: bool,
    include_docs: bool,
    out: &mut Vec<DeviceMediaItem>,
    seen: &mut HashSet<String>,
    depth: usize,
    max_total: usize,
) {
    if depth > 6 || out.len() >= max_total {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        if out.len() >= max_total {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.eq_ignore_ascii_case("TeleVault") || name.eq_ignore_ascii_case("node_modules") {
            continue;
        }
        if path.is_dir() {
            walk_win_media(
                &path,
                &name,
                include_photos,
                include_videos,
                include_audio,
                include_docs,
                out,
                seen,
                depth + 1,
                max_total,
            );
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let abs = path.to_string_lossy().to_string();
        if !seen.insert(abs.clone()) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (kind, _) = classify_win_ext(&ext);
        let want = match kind {
            "photo" => include_photos,
            "video" => include_videos,
            "audio" => include_audio,
            _ => include_docs && !ext.is_empty(),
        };
        if !want {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push(DeviceMediaItem {
            id: out.len() as i64 + 1,
            path: abs,
            name: name.clone(),
            mime: mime_from_filename(&name).to_string(),
            size: meta.len(),
            date_modified: mtime,
            kind: kind.to_string(),
            bucket: bucket.to_string(),
            width: 0,
            height: 0,
            duration_ms: 0,
        });
    }
}

#[allow(dead_code)]
pub fn scan_device_media(include_photos: bool, include_videos: bool) -> Result<Vec<DeviceMediaItem>, String> {
    scan_device_media_extended(include_photos, include_videos, false, false)
}

pub fn scan_device_media_extended(
    include_photos: bool,
    include_videos: bool,
    include_audio: bool,
    include_docs: bool,
) -> Result<Vec<DeviceMediaItem>, String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for (label, path) in win_library_folders() {
        walk_win_media(
            &path,
            &label,
            include_photos,
            include_videos,
            include_audio,
            include_docs,
            &mut items,
            &mut seen,
            0,
            6000,
        );
    }
    items.sort_by(|a, b| b.date_modified.cmp(&a.date_modified));
    Ok(items)
}

pub fn scan_win_extra_dirs(
    dirs: &[String],
    include_photos: bool,
    include_videos: bool,
    include_audio: bool,
    include_docs: bool,
    items: &mut Vec<DeviceMediaItem>,
) {
    let mut seen: HashSet<String> = items.iter().map(|i| i.path.clone()).collect();
    for raw in dirs {
        let p = Path::new(raw.trim());
        if !p.exists() || !p.is_dir() {
            continue;
        }
        let label = p
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(raw.trim())
            .to_string();
        walk_win_media(
            p,
            &label,
            include_photos,
            include_videos,
            include_audio,
            include_docs,
            items,
            &mut seen,
            0,
            8000,
        );
    }
    items.sort_by(|a, b| b.date_modified.cmp(&a.date_modified));
}

pub fn get_local_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn get_network_type() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("1.1.1.1:80").is_ok() {
            return "wifi".to_string();
        }
    }
    "none".to_string()
}

pub fn is_wifi_connected() -> bool {
    get_network_type() == "wifi"
}

pub fn get_device_status() -> DevicePermissionState {
    DevicePermissionState {
        has_media: true,
        has_notifications: true,
        has_all_files: true,
        sdk_int: 34,
        wifi_connected: is_wifi_connected(),
        local_ip: get_local_ip(),
        is_desktop: true,
    }
}

pub fn request_permissions() {}
pub fn request_all_files_access() {}
pub fn request_battery_unrestricted() {}

pub fn set_backup_service_state(
    _enabled: bool,
    _status_text: &str,
    _interval_mins: u64,
    _upload_network: &str,
    _silent: bool,
) {
    // Desktop runs Tokio background sync loop directly inside TeleVault.exe
}

pub fn extract_video_thumbnail_from_url(_url: &str, _token: &str) -> Result<Vec<u8>, String> {
    Err("Streaming video thumbnail generated in WebView2 player".to_string())
}

pub fn save_file_to_gallery(
    local_path: &str,
    file_name: &str,
    _mime_type: &str,
    kind: &str,
) -> Result<String, String> {
    let home = user_home();
    let sub = match kind {
        "image" => "Pictures",
        "video" => "Videos",
        _ => "Downloads",
    };
    let dir = home.join(sub).join("TeleVault");
    fs::create_dir_all(&dir).map_err(|e| format!("{e}"))?;
    let safe_name = Path::new(file_name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file.bin".to_string());
    let mut dst = dir.join(&safe_name);
    if dst.exists() {
        let stem = dst
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let ext = dst
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();
        dst = dir.join(format!("{}_{}{}", stem, crate::config::now_secs(), ext));
    }
    fs::copy(local_path, &dst).map_err(|e| format!("Copy failed: {e}"))?;
    Ok(dst.to_string_lossy().to_string())
}

pub fn list_local_files(dir_path: &str, query: &str) -> Result<serde_json::Value, String> {
    let home = user_home();
    let q = query.trim().to_ascii_lowercase();
    let shortcuts: Vec<serde_json::Value> = win_library_folders()
        .into_iter()
        .map(|(label, p)| serde_json::json!({ "label": label, "path": p.to_string_lossy() }))
        .collect();

    if dir_path == "__drives__" {
        let mut entries = Vec::new();
        for c in b'A'..=b'Z' {
            let root = format!("{}:\\", c as char);
            let p = Path::new(&root);
            if p.exists() {
                entries.push(serde_json::json!({
                    "name": root,
                    "path": root,
                    "is_dir": true,
                    "size": 0,
                    "modified": 0,
                    "mime": "inode/directory",
                    "kind": "dir"
                }));
            }
        }
        return Ok(serde_json::json!({
            "ok": true,
            "current_path": "This PC (Drives)",
            "parent_path": "",
            "root_path": home.to_string_lossy(),
            "has_all_files": true,
            "is_desktop": true,
            "shortcuts": shortcuts,
            "entries": entries,
        }));
    }

    let target = if dir_path.trim().is_empty() {
        home.clone()
    } else {
        let p = PathBuf::from(dir_path);
        if p.exists() && p.is_dir() {
            p
        } else {
            home.clone()
        }
    };

    let parent_path = match target.parent() {
        Some(p) => p.to_string_lossy().to_string(),
        None => "__drives__".to_string(),
    };

    let mut entries = Vec::new();
    let Ok(rd) = fs::read_dir(&target) else {
        return Err(format!("Cannot read folder {}", target.display()));
    };

    let mut raw: Vec<(bool, String, PathBuf, u64, i64)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
            continue;
        }
        let p = entry.path();
        let is_dir = p.is_dir();
        let meta = entry.metadata().ok();
        let size = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        let modified = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        raw.push((is_dir, name, p, size, modified));
    }

    raw.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });

    for (is_dir, name, p, size, modified) in raw.into_iter().take(500) {
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (_, lkind) = classify_win_ext(&ext);
        entries.push(serde_json::json!({
            "name": name,
            "path": p.to_string_lossy(),
            "is_dir": is_dir,
            "size": size,
            "modified": modified,
            "mime": if is_dir { "inode/directory" } else { mime_from_filename(&name) },
            "kind": if is_dir { "dir" } else { lkind },
        }));
    }

    Ok(serde_json::json!({
        "ok": true,
        "current_path": target.to_string_lossy(),
        "parent_path": parent_path,
        "root_path": home.to_string_lossy(),
        "has_all_files": true,
        "is_desktop": true,
        "shortcuts": shortcuts,
        "entries": entries,
    }))
}

pub fn local_file_action(action: &str, src_path: &str, target_arg: &str) -> Result<String, String> {
    let src = PathBuf::from(src_path);
    match action {
        "mkdir" => {
            let dir = if target_arg.trim().is_empty() {
                src
            } else {
                src.join(target_arg.trim())
            };
            fs::create_dir_all(&dir).map_err(|e| format!("{e}"))?;
            Ok(dir.to_string_lossy().to_string())
        }
        "rename" => {
            let nn = target_arg.trim();
            if nn.is_empty() {
                return Err("Missing new name".to_string());
            }
            let dst = src
                .parent()
                .ok_or_else(|| "No parent".to_string())?
                .join(nn);
            fs::rename(&src, &dst).map_err(|e| format!("{e}"))?;
            Ok(dst.to_string_lossy().to_string())
        }
        "copy" | "move" => {
            if !src.is_file() {
                return Err("Select a file to copy/move".to_string());
            }
            let dst_base = PathBuf::from(target_arg.trim());
            let dst = if dst_base.is_dir() {
                dst_base.join(src.file_name().unwrap_or_default())
            } else {
                dst_base
            };
            if action == "move" && fs::rename(&src, &dst).is_ok() {
                return Ok(dst.to_string_lossy().to_string());
            }
            fs::copy(&src, &dst).map_err(|e| format!("{e}"))?;
            if action == "move" {
                let _ = fs::remove_file(&src);
            }
            Ok(dst.to_string_lossy().to_string())
        }
        "delete" => {
            if src.is_dir() {
                fs::remove_dir_all(&src).map_err(|e| format!("{e}"))?;
            } else if src.exists() {
                fs::remove_file(&src).map_err(|e| format!("{e}"))?;
            }
            Ok("deleted".to_string())
        }
        "share" => {
            // Reveal & highlight file inside Windows Explorer so user can drag/open/share anywhere
            let arg = format!("/select,\"{}\"", src.to_string_lossy());
            Command::new("explorer.exe")
                .raw_arg(&arg)
                .spawn()
                .map_err(|e| format!("{e}"))?;
            Ok("Opened in Windows Explorer".to_string())
        }
        _ => Err("Unknown file action".to_string()),
    }
}

use std::os::windows::process::CommandExt;

pub fn analyze_storage() -> Result<serde_json::Value, String> {
    let home = user_home();
    let (total_bytes, free_bytes) = disk_space_for_path(&home);

    let items = scan_device_media_extended(true, true, true, true)?;
    let mut img_b = 0u64;
    let mut vid_b = 0u64;
    let mut aud_b = 0u64;
    let mut doc_b = 0u64;
    let mut arch_b = 0u64;
    let mut apk_b = 0u64;
    let mut img_c = 0usize;
    let mut vid_c = 0usize;
    let mut aud_c = 0usize;
    let mut doc_c = 0usize;
    let mut arch_c = 0usize;
    let mut apk_c = 0usize;
    let mut large = Vec::new();
    let mut candidates = Vec::new();

    for it in &items {
        let ext = Path::new(&it.name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (_, lkind) = classify_win_ext(&ext);
        match it.kind.as_str() {
            "photo" => {
                img_b += it.size;
                img_c += 1;
            }
            "video" => {
                vid_b += it.size;
                vid_c += 1;
            }
            "audio" => {
                aud_b += it.size;
                aud_c += 1;
            }
            _ if lkind == "archive" => {
                arch_b += it.size;
                arch_c += 1;
            }
            _ if lkind == "apk" => {
                apk_b += it.size;
                apk_c += 1;
            }
            _ => {
                doc_b += it.size;
                doc_c += 1;
            }
        }
        if it.size >= 20 * 1024 * 1024 {
            large.push(it.clone());
        }
        if candidates.len() < 2000 && it.size > 4096 {
            candidates.push(serde_json::to_value(it).unwrap_or_default());
        }
    }
    large.sort_by(|a, b| b.size.cmp(&a.size));
    large.truncate(40);

    Ok(serde_json::json!({
        "ok": true,
        "total_bytes": total_bytes,
        "free_bytes": free_bytes,
        "has_all_files": true,
        "images_bytes": img_b, "images_count": img_c,
        "videos_bytes": vid_b, "videos_count": vid_c,
        "audio_bytes": aud_b, "audio_count": aud_c,
        "docs_bytes": doc_b, "docs_count": doc_c,
        "archives_bytes": arch_b, "archives_count": arch_c,
        "apk_bytes": apk_b, "apk_count": apk_c,
        "large_files": large,
        "candidates": candidates,
    }))
}

fn disk_space_for_path(path: &Path) -> (u64, u64) {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    unsafe {
        if GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total),
            Some(&mut total_free),
        )
        .is_ok()
        {
            return (total, free_avail);
        }
    }
    (0, 0)
}

pub fn decode_local_image_jpeg(path: &str, max_dim: i32) -> Result<Vec<u8>, String> {
    let dim = max_dim.max(64) as u32;
    let img = image::open(path).map_err(|e| format!("Image open error: {e}"))?;
    let resized = if img.width() > dim || img.height() > dim {
        img.thumbnail(dim, dim)
    } else {
        img
    };
    let mut out = Cursor::new(Vec::new());
    resized
        .write_to(&mut out, ImageFormat::Jpeg)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok(out.into_inner())
}

pub fn scan_local_faces(scanned_json: &str, max_new: i32) -> Result<String, String> {
    let skip: HashSet<String> = serde_json::from_str(scanned_json).unwrap_or_default();
    let photos = scan_device_media_extended(true, false, false, false)?;
    let mut out = Vec::new();
    let mut checked = 0i32;

    for p in photos {
        if checked >= max_new {
            break;
        }
        if skip.contains(&p.path) {
            continue;
        }
        checked += 1;
        let Ok(img) = image::open(&p.path) else {
            continue;
        };
        let small = img.thumbnail(160, 160).to_rgb8();
        let (w, h) = small.dimensions();
        if w < 32 || h < 32 {
            continue;
        }

        // Fast local skin-tone bounding region detector (100% offline, zero external libs)
        let mut sx_sum = 0f64;
        let mut sy_sum = 0f64;
        let mut skin_cnt = 0usize;
        for y in 0..(h * 3 / 4) {
            for x in 0..w {
                let px = small.get_pixel(x, y);
                let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
                let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
                let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
                if cb >= 77.0 && cb <= 127.0 && cr >= 133.0 && cr <= 173.0 {
                    sx_sum += x as f64;
                    sy_sum += y as f64;
                    skin_cnt += 1;
                }
            }
        }
        let ratio = skin_cnt as f64 / ((w * h) as f64);
        if !(0.03..=0.65).contains(&ratio) {
            continue;
        }
        let cx = (sx_sum / skin_cnt as f64) as i32;
        let cy = (sy_sum / skin_cnt as f64) as i32;
        let half = (w.min(h) as i32 / 4).max(10);
        let x0 = (cx - half).max(0) as u32;
        let y0 = (cy - half).max(0) as u32;
        let cw = (half as u32 * 2).min(w - x0).max(8);
        let ch = (half as u32 * 2).min(h - y0).max(8);

        let crop = image::imageops::crop_imm(&small, x0, y0, cw, ch).to_image();
        let grid = image::imageops::resize(&crop, 8, 8, image::imageops::FilterType::Triangle);
        let mut lums = [0f32; 64];
        let mut mean = 0f32;
        for yy in 0..8 {
            for xx in 0..8 {
                let px = grid.get_pixel(xx, yy);
                let l = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
                let idx = (yy * 8 + xx) as usize;
                lums[idx] = l;
                mean += l;
            }
        }
        mean /= 64.0;
        let vec: Vec<f32> = lums.iter().map(|v| *v - mean).collect();
        out.push(serde_json::json!({ "path": p.path, "vec": vec }));
    }

    serde_json::to_string(&out).map_err(|e| format!("{e}"))
}
