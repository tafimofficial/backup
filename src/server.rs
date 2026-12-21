use crate::platform as android_bridge;
use crate::backup::BackupEngine;
use crate::config::{AppConfig, ConfigStore};
use crate::drive::{self, DriveEngine, StarEntry};
use crate::localsend::{
    discover_bot_api_servers, discover_devices, probe_localsend_device, send_file_localsend,
    test_bot_api_config, LanApiServer,
};
use crate::telegram::{
    classify_message_media, mime_from_filename, parse_split_part_name, TelegramManager,
};
use crate::thumb::ThumbEngine;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use grammers_client::media::Media;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ConfigStore>,
    pub tg: Arc<TelegramManager>,
    pub thumb: Arc<ThumbEngine>,
    pub backup: Arc<BackupEngine>,
    pub drive: Arc<DriveEngine>,
    pub lan: Arc<LanApiServer>,
    pub auth_token: String,
    pub port: u16,
}

pub async fn start_local_server(state: AppState) -> Result<u16, String> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .map_err(|e| format!("Failed binding local server: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("local_addr failed: {e}"))?
        .port();

    let mut full_state = state;
    full_state.port = port;

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/styles.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/request_code", post(api_request_code))
        .route("/api/auth/submit_code", post(api_submit_code))
        .route("/api/auth/submit_password", post(api_submit_password))
        .route("/api/auth/cancel", post(api_cancel_login))
        .route("/api/auth/logout", post(api_logout))
        .route("/api/dialogs", get(api_dialogs))
        .route("/api/media/{peer_id}", get(api_media_list))
        .route("/api/media/{peer_id}/{msg_id}/thumb", get(api_media_thumb))
        .route("/api/media/{peer_id}/{msg_id}/stream", get(api_media_stream))
        .route("/api/media/{peer_id}/{msg_id}/save", post(api_media_save))
        .route(
            "/api/media/{peer_id}/{msg_id}/localsend",
            post(api_media_localsend),
        )
        .route("/api/backup/status", get(api_backup_status))
        .route("/api/backup/folders", get(api_backup_folders))
        .route("/api/backup/sync_cloud", post(api_backup_sync_cloud))
        .route("/api/backup/build_manifest", post(api_backup_build_manifest))
        .route("/api/backup/scan", post(api_backup_scan))
        .route("/api/backup/retry", post(api_backup_retry))
        .route("/api/backup/export", post(api_backup_export))
        .route("/api/backup/import", post(api_backup_import))
        .route("/api/device/status", get(api_device_status))
        .route("/api/device/permissions", post(api_request_permissions))
        .route("/api/device/battery", post(api_request_battery))
        .route("/api/settings", get(api_get_settings).post(api_save_settings))
        .route("/api/localsend/discover", post(api_localsend_discover))
        .route("/api/localsend/test", post(api_localsend_test))
        .route("/api/bot/discover", post(api_bot_discover))
        .route("/api/bot/test", post(api_bot_test))
        .route("/api/cache/clear", post(api_cache_clear))
        .route("/api/logs", get(api_logs))
        // Cloud Drive, Folders, Split & Private AES-256 Vault
        .route("/api/drive/folder", get(api_drive_folder).post(api_drive_create_folder))
        .route("/api/drive/folder/link", post(api_drive_link_folder))
        .route("/api/drive/folder/update", post(api_drive_update_folder))
        .route("/api/drive/folder/delete", post(api_drive_delete_folder))
        .route("/api/drive/sync", post(api_drive_sync))
        .route("/api/drive/upload", post(api_drive_upload))
        .route("/api/drive/upload_local", post(api_drive_upload_local))
        .route("/api/drive/drop_paths", post(api_drive_drop_paths))
        .route("/api/drive/file/{file_id}/stream", get(api_drive_file_stream))
        .route("/api/drive/file/{file_id}/save", post(api_drive_file_save))
        .route("/api/drive/file/move", post(api_drive_file_move))
        .route("/api/drive/file/delete", post(api_drive_file_delete))
        .route("/api/vault/status", get(api_vault_status))
        .route("/api/vault/unlock", post(api_vault_unlock))
        .route("/api/vault/lock", post(api_vault_lock))
        // Stars, Local File Manager, ZIP, Storage Cleaner & On-Device Faces
        .route("/api/stars", get(api_stars_list))
        .route("/api/stars/toggle", post(api_stars_toggle))
        .route("/api/files/list", get(api_files_list))
        .route("/api/files/action", post(api_files_action))
        .route("/api/files/all_access", post(api_files_all_access))
        .route("/api/files/preview", get(api_files_preview))
        .route("/api/files/zip/list", get(api_zip_list))
        .route("/api/files/zip/extract", post(api_zip_extract))
        .route("/api/files/zip/create", post(api_zip_create))
        .route("/api/cleaner/analyze", get(api_cleaner_analyze))
        .route("/api/cleaner/delete_paths", post(api_cleaner_delete))
        .route("/api/faces", get(api_faces_get))
        .route("/api/faces/scan", post(api_faces_scan))
        .route("/api/faces/rename", post(api_faces_rename))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024 * 1024))
        .with_state(full_state);

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            log::error!("Local HTTP server exited: {e}");
        }
    });

    Ok(port)
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

fn check_auth(state: &AppState, headers: &HeaderMap, token_q: Option<&str>) -> bool {
    if let Some(t) = token_q {
        if t == state.auth_token {
            return true;
        }
    }
    if let Some(v) = headers.get("x-vault-token").and_then(|v| v.to_str().ok()) {
        if v == state.auth_token {
            return true;
        }
    }
    false
}

fn unauth_json() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "ok": false, "error": "Unauthorized" })),
    )
        .into_response()
}

fn err_json(code: StatusCode, msg: impl Into<String>) -> Response {
    (
        code,
        Json(serde_json::json!({ "ok": false, "error": msg.into() })),
    )
        .into_response()
}

async fn serve_index(State(st): State<AppState>) -> impl IntoResponse {
    let injected = INDEX_HTML.replace("{{VAULT_TOKEN}}", &st.auth_token);
    Html(injected)
}

async fn serve_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES_CSS)
}

async fn serve_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn api_auth_status(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let res = st.tg.auth_status().await;
    Json(serde_json::json!({ "ok": true, "auth": res })).into_response()
}

#[derive(Deserialize)]
struct RequestCodeBody {
    phone: String,
    api_id: Option<i32>,
    api_hash: Option<String>,
}

async fn api_request_code(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<RequestCodeBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st
        .tg
        .request_code(body.phone, body.api_id, body.api_hash)
        .await
    {
        Ok(auth) => Json(serde_json::json!({ "ok": true, "auth": auth })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct SubmitCodeBody {
    code: String,
}

async fn api_submit_code(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<SubmitCodeBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.tg.submit_code(body.code).await {
        Ok(auth) => {
            if auth.state == "authorized" {
                let bk = Arc::clone(&st.backup);
                tokio::spawn(async move {
                    bk.ensure_mtproto_backup_ready(true).await;
                });
            }
            Json(serde_json::json!({ "ok": true, "auth": auth })).into_response()
        }
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct SubmitPasswordBody {
    password: String,
}

async fn api_submit_password(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<SubmitPasswordBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.tg.submit_password(body.password).await {
        Ok(auth) => {
            if auth.state == "authorized" {
                let bk = Arc::clone(&st.backup);
                tokio::spawn(async move {
                    bk.ensure_mtproto_backup_ready(true).await;
                });
            }
            Json(serde_json::json!({ "ok": true, "auth": auth })).into_response()
        }
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_cancel_login(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    st.tg.cancel_pending_login().await;
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_logout(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.tg.logout().await {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct DialogsQuery {
    token: Option<String>,
    refresh: Option<bool>,
}

async fn api_dialogs(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DialogsQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.tg.list_dialogs(q.refresh.unwrap_or(false)).await {
        Ok(dialogs) => Json(serde_json::json!({ "ok": true, "dialogs": dialogs })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct MediaQuery {
    token: Option<String>,
    filter: Option<String>,
    offset_id: Option<i32>,
    limit: Option<usize>,
}

async fn api_media_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(peer_id): Path<i64>,
    Query(q): Query<MediaQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let filter = q.filter.as_deref().unwrap_or("media");
    let offset_id = q.offset_id.unwrap_or(0);
    let limit = q.limit.unwrap_or(30);
    match st.tg.list_media(peer_id, filter, offset_id, limit).await {
        Ok(page) => Json(serde_json::json!({ "ok": true, "page": page })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_media_thumb(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((peer_id, msg_id)): Path<(i64, i32)>,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st
        .thumb
        .get_or_build_thumb(peer_id, msg_id, st.port, &st.auth_token)
        .await
    {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => (StatusCode::NOT_FOUND, e).into_response(),
    }
}

#[derive(Deserialize)]
struct StreamQuery {
    token: Option<String>,
    download: Option<bool>,
    parts: Option<String>,
}

fn resolve_part_slice(part_sizes: &[u64], start: u64, end: u64) -> Option<(usize, u64, u64)> {
    if part_sizes.is_empty() || end < start {
        return None;
    }
    let total: u64 = part_sizes.iter().sum();
    if start >= total || end >= total {
        return None;
    }
    let mut acc = 0u64;
    for (idx, &sz) in part_sizes.iter().enumerate() {
        let next_acc = acc.saturating_add(sz);
        if start < next_acc {
            return Some((idx, start - acc, end - start + 1));
        }
        acc = next_acc;
    }
    None
}

async fn load_doc_parts_by_ids(
    tg: &TelegramManager,
    peer_id: i64,
    msg_ids: &[i32],
) -> Result<Vec<(grammers_client::media::Document, u64)>, String> {
    let mut docs = Vec::with_capacity(msg_ids.len());
    for &mid in msg_ids {
        let msg = tg.get_message(peer_id, mid).await?;
        let Some(Media::Document(doc)) = msg.media() else {
            return Err(format!("Message {mid} is not a streamable document"));
        };
        let sz = doc.size().unwrap_or(0) as u64;
        docs.push((doc, sz));
    }
    Ok(docs)
}

fn stream_multi_part_documents(
    client: grammers_client::Client,
    docs: Vec<(grammers_client::media::Document, u64)>,
    mime: String,
    disposition: String,
    headers: &HeaderMap,
) -> Response {
    if docs.is_empty() {
        return (StatusCode::NOT_FOUND, "No document parts").into_response();
    }
    let total: u64 = docs.iter().map(|(_, sz)| *sz).sum();
    if total == 0 {
        let first_doc = docs[0].0.clone();
        let dl = client.iter_download(&first_doc);
        let stream = futures_util::stream::unfold(dl, |mut dl| async move {
            match dl.next().await {
                Ok(Some(chunk)) => Some((Ok::<Bytes, std::io::Error>(Bytes::from(chunk)), dl)),
                Ok(None) => None,
                Err(e) => Some((Err(std::io::Error::other(format!("{e}"))), dl)),
            }
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CONTENT_DISPOSITION, disposition)
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let sizes: Vec<u64> = docs.iter().map(|(_, sz)| *sz).collect();
    let range = parse_range_header(headers, total);
    let (status, start, end) = match range {
        Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
        None => (StatusCode::OK, 0, total - 1),
    };
    let Some((start_idx, offset_in_part, len)) = resolve_part_slice(&sizes, start, end) else {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    };

    const CHUNK: u64 = 512 * 1024;
    let skip_chunks = (offset_in_part / CHUNK) as i32;
    let first_skip = (offset_in_part % CHUNK) as usize;
    let first_part_rem = sizes[start_idx] - offset_in_part;
    let init_dl = client
        .iter_download(&docs[start_idx].0)
        .chunk_size(CHUNK as i32)
        .skip_chunks(skip_chunks);

    let stream = futures_util::stream::unfold(
        (client, docs, start_idx, init_dl, first_skip, first_part_rem, len),
        |(client, docs, mut idx, mut dl, mut skip, mut part_rem, mut total_rem)| async move {
            loop {
                if total_rem == 0 {
                    return None;
                }
                while part_rem == 0 {
                    idx += 1;
                    if idx >= docs.len() {
                        return None;
                    }
                    part_rem = docs[idx].1;
                    skip = 0;
                    dl = client
                        .iter_download(&docs[idx].0)
                        .chunk_size(CHUNK as i32)
                        .skip_chunks(0);
                }
                match dl.next().await {
                    Ok(Some(mut chunk)) => {
                        if skip >= chunk.len() {
                            skip -= chunk.len();
                            continue;
                        }
                        if skip > 0 {
                            chunk.drain(..skip);
                            skip = 0;
                        }
                        let take = (chunk.len() as u64).min(part_rem).min(total_rem) as usize;
                        if take == 0 {
                            continue;
                        }
                        part_rem -= take as u64;
                        total_rem -= take as u64;
                        chunk.truncate(take);
                        return Some((
                            Ok::<Bytes, std::io::Error>(Bytes::from(chunk)),
                            (client, docs, idx, dl, 0, part_rem, total_rem),
                        ));
                    }
                    Ok(None) => {
                        if part_rem == 0 {
                            continue;
                        }
                        return None;
                    }
                    Err(e) => {
                        return Some((
                            Err(std::io::Error::other(format!("{e}"))),
                            (client, docs, idx, dl, 0, 0, 0),
                        ))
                    }
                }
            }
        },
    );

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len)
        .header(header::CONTENT_DISPOSITION, disposition);
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn parse_range_header(headers: &HeaderMap, total: u64) -> Option<(u64, u64)> {
    let raw = headers.get(header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s_part, e_part) = spec.split_once('-')?;
    if total == 0 {
        return None;
    }
    if s_part.is_empty() {
        let suffix: u64 = e_part.parse().ok()?;
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = s_part.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if e_part.is_empty() {
        total - 1
    } else {
        e_part.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

async fn api_media_stream(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((peer_id, msg_id)): Path<(i64, i32)>,
    Query(q): Query<StreamQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }

    if let Some(parts_str) = q.parts.as_deref() {
        let part_ids: Vec<i32> = parts_str
            .split(',')
            .filter_map(|s| s.trim().parse::<i32>().ok())
            .filter(|&id| id > 0)
            .collect();
        if part_ids.len() > 1 {
            let client = match st.tg.get_client().await {
                Ok(c) => c,
                Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
            };
            let docs = match load_doc_parts_by_ids(&st.tg, peer_id, &part_ids).await {
                Ok(d) => d,
                Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
            };
            let first_name = docs[0].0.name().unwrap_or("");
            let base_name = parse_split_part_name(first_name)
                .map(|(b, _)| b.to_string())
                .unwrap_or_else(|| format!("split_media_{msg_id}.mp4"));
            let split_mime = mime_from_filename(&base_name).to_string();
            let split_disp = if q.download.unwrap_or(false) {
                format!("attachment; filename=\"{}\"", base_name.replace('"', "_"))
            } else {
                format!("inline; filename=\"{}\"", base_name.replace('"', "_"))
            };
            return stream_multi_part_documents(client, docs, split_mime, split_disp, &headers);
        }
    }

    let msg = match st.tg.get_message(peer_id, msg_id).await {
        Ok(m) => m,
        Err(e) => return (StatusCode::NOT_FOUND, e).into_response(),
    };
    let info = classify_message_media(peer_id, &msg);
    let file_name = info
        .as_ref()
        .map(|i| i.file_name.clone())
        .unwrap_or_else(|| format!("media_{msg_id}.bin"));
    let mime = info
        .as_ref()
        .map(|i| i.mime_type.clone())
        .unwrap_or_else(|| mime_from_filename(&file_name).to_string());
    let disposition = if q.download.unwrap_or(false) {
        format!("attachment; filename=\"{}\"", file_name.replace('"', "_"))
    } else {
        format!("inline; filename=\"{}\"", file_name.replace('"', "_"))
    };

    // Fast path: if cached on disk completely, stream from disk with exact Range support!
    let cache_path = st.thumb.file_cache_path(peer_id, msg_id, &file_name);
    if let Ok(meta) = tokio::fs::metadata(&cache_path).await {
        let disk_len = meta.len();
        let expected = info.as_ref().map(|i| i.size).unwrap_or(0);
        if disk_len > 0 && (expected == 0 || disk_len == expected) {
            return serve_file_with_range(&cache_path, disk_len, &mime, &disposition, &headers)
                .await;
        }
    }

    let media = match msg.media() {
        Some(m) => m,
        None => return (StatusCode::NOT_FOUND, "No media").into_response(),
    };

    match media {
        Media::Photo(photo) => {
            let client = match st.tg.get_client().await {
                Ok(c) => c,
                Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
            };
            let mut dl = client.iter_download(&photo);
            let mut bytes = Vec::new();
            while let Ok(Some(chunk)) = dl.next().await {
                bytes.extend_from_slice(&chunk);
            }
            if !bytes.is_empty() {
                let _ = tokio::fs::write(&cache_path, &bytes).await;
                st.thumb.enforce_cache_budget();
            }
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::CONTENT_LENGTH, bytes.len())
                .header(header::CONTENT_DISPOSITION, disposition)
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Media::Document(doc) => {
            let total = doc.size().unwrap_or(0) as u64;
            let client = match st.tg.get_client().await {
                Ok(c) => c,
                Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
            };

            // If image document (<=50MB), cache it on disk so lightbox & repeat views are instant!
            if total > 0 && total <= 50 * 1024 * 1024 && mime.starts_with("image/") {
                if client.download_media(&doc, &cache_path).await.is_ok() {
                    st.thumb.enforce_cache_budget();
                    if !q.download.unwrap_or(false) && (mime == "image/heic" || mime == "image/heif") {
                        let p = cache_path.to_string_lossy().to_string();
                        if let Ok(Ok(jpg)) = tokio::task::spawn_blocking(move || {
                            android_bridge::decode_local_image_jpeg(&p, 1800)
                        })
                        .await
                        {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "image/jpeg")
                                .header(header::CONTENT_LENGTH, jpg.len())
                                .body(Body::from(jpg))
                                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                        }
                    }
                    if let Ok(meta) = tokio::fs::metadata(&cache_path).await {
                        return serve_file_with_range(
                            &cache_path,
                            meta.len(),
                            &mime,
                            &disposition,
                            &headers,
                        )
                        .await;
                    }
                }
            }

            if parse_split_part_name(&file_name).is_some() {
                if let Ok(Some((base_name, split_docs))) =
                    st.tg.resolve_split_parts_around(peer_id, msg_id).await
                {
                    let split_mime = mime_from_filename(&base_name).to_string();
                    let split_disp = if q.download.unwrap_or(false) {
                        format!("attachment; filename=\"{}\"", base_name.replace('"', "_"))
                    } else {
                        format!("inline; filename=\"{}\"", base_name.replace('"', "_"))
                    };
                    return stream_multi_part_documents(
                        client,
                        split_docs,
                        split_mime,
                        split_disp,
                        &headers,
                    );
                }
            }

            stream_multi_part_documents(client, vec![(doc, total)], mime, disposition, &headers)
        }
        _ => (StatusCode::BAD_REQUEST, "Unsupported media").into_response(),
    }
}

async fn serve_file_with_range(
    path: &std::path::Path,
    total: u64,
    mime: &str,
    disposition: &str,
    headers: &HeaderMap,
) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::NOT_FOUND, format!("{e}")).into_response(),
    };

    let range = parse_range_header(headers, total);
    let (status, start, end) = match range {
        Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
        None => (StatusCode::OK, 0, total.saturating_sub(1)),
    };
    let len = if total == 0 { 0 } else { end - start + 1 };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }

    let stream = ReaderStream::with_capacity(file.take(len), 128 * 1024);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len)
        .header(header::CONTENT_DISPOSITION, disposition);
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn ensure_media_cached(
    st: &AppState,
    peer_id: i64,
    msg_id: i32,
) -> Result<(std::path::PathBuf, String, String, String), String> {
    let msg = st.tg.get_message(peer_id, msg_id).await?;
    let info = classify_message_media(peer_id, &msg)
        .ok_or_else(|| "Message has no downloadable media".to_string())?;
    let cache_path = st.thumb.file_cache_path(peer_id, msg_id, &info.file_name);

    let already_ok = tokio::fs::metadata(&cache_path)
        .await
        .map(|m| m.len() > 0 && (info.size == 0 || m.len() == info.size))
        .unwrap_or(false);

    if !already_ok {
        let client = st.tg.get_client().await?;
        let media = msg
            .media()
            .ok_or_else(|| "Media missing".to_string())?;
        match media {
            Media::Photo(p) => {
                client
                    .download_media(&p, &cache_path)
                    .await
                    .map_err(|e| format!("Download photo failed: {e}"))?;
            }
            Media::Document(d) => {
                client
                    .download_media(&d, &cache_path)
                    .await
                    .map_err(|e| format!("Download file failed: {e}"))?;
            }
            _ => return Err("Unsupported media type".to_string()),
        }
        st.thumb.enforce_cache_budget();
    }

    Ok((cache_path, info.file_name, info.mime_type, info.kind))
}

async fn api_media_save(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((peer_id, msg_id)): Path<(i64, i32)>,
    Query(q): Query<StreamQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    if let Some(parts_str) = q.parts.as_deref() {
        let part_ids: Vec<i32> = parts_str
            .split(',')
            .filter_map(|s| s.trim().parse::<i32>().ok())
            .filter(|&id| id > 0)
            .collect();
        if part_ids.len() > 1 {
            let docs = match load_doc_parts_by_ids(&st.tg, peer_id, &part_ids).await {
                Ok(d) => d,
                Err(e) => return err_json(StatusCode::BAD_GATEWAY, e),
            };
            let first_name = docs[0].0.name().unwrap_or("");
            let base_name = parse_split_part_name(first_name)
                .map(|(b, _)| b.to_string())
                .unwrap_or_else(|| format!("split_media_{msg_id}.mp4"));
            let mime = mime_from_filename(&base_name).to_string();
            let kind = if mime.starts_with("video/") {
                "video"
            } else if mime.starts_with("audio/") {
                "audio"
            } else if mime.starts_with("image/") {
                "image"
            } else {
                "file"
            }
            .to_string();
            let joined_path = st.thumb.file_cache_path(peer_id, msg_id, &base_name);
            let _ = tokio::fs::remove_file(&joined_path).await;
            let client = match st.tg.get_client().await {
                Ok(c) => c,
                Err(e) => return err_json(StatusCode::BAD_GATEWAY, e),
            };
            for (i, (doc, _)) in docs.into_iter().enumerate() {
                let tmp_part = st
                    .config
                    .paths
                    .file_cache_dir
                    .join(format!("savpart_{msg_id}_{i}.tmp"));
                if let Err(e) = client.download_media(&doc, &tmp_part).await {
                    let _ = tokio::fs::remove_file(&tmp_part).await;
                    let _ = tokio::fs::remove_file(&joined_path).await;
                    return err_json(StatusCode::BAD_GATEWAY, format!("Part download error: {e}"));
                }
                let src = tmp_part.clone();
                let dst = joined_path.clone();
                let append_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                    use std::fs::OpenOptions;
                    let mut in_f = std::fs::File::open(&src).map_err(|e| format!("{e}"))?;
                    let mut out_f = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&dst)
                        .map_err(|e| format!("{e}"))?;
                    std::io::copy(&mut in_f, &mut out_f).map_err(|e| format!("{e}"))?;
                    Ok(())
                })
                .await;
                let _ = tokio::fs::remove_file(&tmp_part).await;
                if let Err(e) = append_res {
                    return err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}"));
                }
            }
            let p = joined_path.to_string_lossy().to_string();
            let bn = base_name.clone();
            let res = tokio::task::spawn_blocking(move || {
                android_bridge::save_file_to_gallery(&p, &bn, &mime, &kind)
            })
            .await;
            st.thumb.enforce_cache_budget();
            return match res {
                Ok(Ok(saved_path)) => {
                    Json(serde_json::json!({ "ok": true, "saved": saved_path })).into_response()
                }
                Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
                Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
            };
        }
    }
    match ensure_media_cached(&st, peer_id, msg_id).await {
        Ok((cache_path, file_name, mime, kind)) => {
            let p = cache_path.to_string_lossy().to_string();
            let res = tokio::task::spawn_blocking(move || {
                android_bridge::save_file_to_gallery(&p, &file_name, &mime, &kind)
            })
            .await;
            match res {
                Ok(Ok(saved_path)) => {
                    Json(serde_json::json!({ "ok": true, "saved": saved_path })).into_response()
                }
                Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
                Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
            }
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize, Default)]
struct LocalSendOverride {
    host: Option<String>,
    port: Option<u16>,
    scheme: Option<String>,
    pin: Option<String>,
}

async fn api_media_localsend(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((peer_id, msg_id)): Path<(i64, i32)>,
    Query(q): Query<TokenQuery>,
    body: Option<Json<LocalSendOverride>>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let mut cfg = st.config.get_config();
    if let Some(Json(ov)) = body {
        if let Some(h) = ov.host.filter(|s| !s.trim().is_empty()) {
            cfg.localsend_target_host = h;
        }
        if let Some(p) = ov.port.filter(|&p| p > 0) {
            cfg.localsend_target_port = p;
        }
        if let Some(s) = ov.scheme.filter(|s| !s.trim().is_empty()) {
            cfg.localsend_target_scheme = s;
        }
        if let Some(pin) = ov.pin {
            if !pin.trim().is_empty() {
                cfg.localsend_pin = pin;
            }
        }
    }

    match ensure_media_cached(&st, peer_id, msg_id).await {
        Ok((cache_path, file_name, mime, _)) => {
            match send_file_localsend(&cfg, &st.config.device_model, &cache_path, &file_name, &mime)
                .await
            {
                Ok(msg) => {
                    st.config.add_log("INFO", msg.clone());
                    Json(serde_json::json!({ "ok": true, "message": msg })).into_response()
                }
                Err(e) => {
                    st.config.add_log("ERROR", e.clone());
                    err_json(StatusCode::BAD_GATEWAY, e)
                }
            }
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_backup_status(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let status = st.backup.status().await;
    Json(serde_json::json!({ "ok": true, "backup": status })).into_response()
}

#[derive(Deserialize)]
struct BackupFoldersQuery {
    token: Option<String>,
    extra: Option<String>,
}

async fn api_backup_folders(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<BackupFoldersQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let mut cfg = st.config.get_config();
    if let Some(extra) = q.extra.as_deref() {
        for part in extra.split(['|', '\n']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !cfg.backup_folders.iter().any(|x| x == trimmed) {
                cfg.backup_folders.push(trimmed.to_string());
            }
        }
    }
    let effective_mode = if cfg.backup_folder_mode.trim().is_empty() {
        if cfg.backup_folders.is_empty() {
            "all_except_excluded".to_string()
        } else {
            "only_selected".to_string()
        }
    } else {
        cfg.backup_folder_mode.trim().to_string()
    };
    let cfg_scan = cfg.clone();
    let res = tokio::task::spawn_blocking(move || crate::backup::list_device_folder_stats(&cfg_scan))
        .await;
    match res {
        Ok(Ok(folders)) => Json(serde_json::json!({
            "ok": true,
            "mode": effective_mode,
            "backup_folders": cfg.backup_folders,
            "excluded_folders": cfg.excluded_folders,
            "folders": folders,
        }))
        .into_response(),
        Ok(Err(e)) => Json(serde_json::json!({
            "ok": false,
            "error": e,
            "mode": effective_mode,
            "backup_folders": cfg.backup_folders,
            "excluded_folders": cfg.excluded_folders,
            "folders": [],
        }))
        .into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize, Default)]
struct SyncCloudBody {
    #[serde(default)]
    force_full: bool,
}

async fn api_backup_sync_cloud(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    body: Option<Json<SyncCloudBody>>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let force_full = body.map(|b| b.force_full).unwrap_or(false);
    match st.backup.sync_remote_receipts(force_full).await {
        Ok((scanned, imported)) => Json(serde_json::json!({
            "ok": true,
            "scanned": scanned,
            "imported": imported,
        }))
        .into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_backup_build_manifest(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let backup = Arc::clone(&st.backup);
    tokio::spawn(async move {
        if let Err(err) = backup.build_and_upload_channel_manifest().await {
            backup
                .sync_log_warn(format!("Channel manifest build error: {err}"));
        }
    });
    Json(serde_json::json!({ "ok": true, "started": true })).into_response()
}

async fn api_backup_scan(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let backup = Arc::clone(&st.backup);
    tokio::spawn(async move {
        backup.sync_once(true).await;
    });
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_backup_retry(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    st.backup.retry_failed().await;
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_backup_export(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    if let Err(e) = st.config.save_backup_state() {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}"));
    }
    let src = st
        .config
        .paths
        .backup_state_path
        .to_string_lossy()
        .to_string();
    let res = tokio::task::spawn_blocking(move || {
        android_bridge::save_file_to_gallery(
            &src,
            "TeleVault_Backup_Record.json",
            "application/json",
            "file",
        )
    })
    .await;
    match res {
        Ok(Ok(saved)) => Json(serde_json::json!({ "ok": true, "saved": saved })).into_response(),
        Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn api_backup_import(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(imported): Json<crate::config::BackupState>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let added = {
        let mut cur = st.config.backup_state.write().unwrap();
        let before = cur.uploaded_keys.len();
        cur.uploaded_keys.extend(imported.uploaded_keys);
        let added = cur.uploaded_keys.len().saturating_sub(before);
        cur.total_uploaded_count = cur
            .total_uploaded_count
            .max(cur.uploaded_keys.len() as u64);
        cur.total_uploaded_bytes = cur.total_uploaded_bytes.max(imported.total_uploaded_bytes);
        added
    };
    if let Err(e) = st.config.save_backup_state() {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}"));
    }
    st.backup.invalidate_pending_cache().await;
    st.config
        .add_log("INFO", format!("Imported {added} uploaded record key(s)"));
    Json(serde_json::json!({ "ok": true, "added": added })).into_response()
}

async fn api_device_status(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let dev = tokio::task::spawn_blocking(android_bridge::get_device_status)
        .await
        .unwrap_or_else(|_| android_bridge::get_device_status());
    Json(serde_json::json!({ "ok": true, "device": dev })).into_response()
}

async fn api_request_permissions(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    tokio::task::spawn_blocking(android_bridge::request_permissions)
        .await
        .ok();
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_request_battery(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    tokio::task::spawn_blocking(android_bridge::request_battery_unrestricted)
        .await
        .ok();
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_get_settings(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let cfg = st.config.get_config();
    let (cache_bytes, cache_count) = st.thumb.cache_stats();
    let local_ip = tokio::task::spawn_blocking(android_bridge::get_local_ip)
        .await
        .unwrap_or_else(|_| "127.0.0.1".to_string());
    Json(serde_json::json!({
        "ok": true,
        "settings": cfg,
        "cache_bytes": cache_bytes,
        "cache_count": cache_count,
        "local_ip": local_ip,
        "device_model": st.config.device_model,
    }))
    .into_response()
}

async fn api_save_settings(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(new_cfg): Json<AppConfig>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let old_cfg = st.config.get_config();
    if let Err(e) = st.config.save_config(new_cfg.clone()) {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("Save error: {e}"));
    }

    if old_cfg.api_id != new_cfg.api_id || old_cfg.proxy_url != new_cfg.proxy_url {
        st.tg.reset_connection().await;
    }

    st.backup.invalidate_pending_cache().await;
    if old_cfg.backup_chat_id != new_cfg.backup_chat_id || old_cfg.bot_chat_id != new_cfg.bot_chat_id {
        let bk = Arc::clone(&st.backup);
        tokio::spawn(async move {
            let _ = bk.sync_remote_receipts(false).await;
        });
    }
    st.lan.sync_with_config().await;
    if new_cfg.backup_enabled {
        android_bridge::set_backup_service_state(
            true,
            "Auto-Backup active",
            new_cfg.backup_interval_mins,
            &new_cfg.upload_network,
            new_cfg.silent_background,
        );
        st.backup.trigger_scan();
    } else {
        android_bridge::set_backup_service_state(
            false,
            "Auto-Backup paused",
            new_cfg.backup_interval_mins,
            &new_cfg.upload_network,
            new_cfg.silent_background,
        );
    }

    st.config.add_log("INFO", "Settings saved");
    Json(serde_json::json!({ "ok": true, "settings": new_cfg })).into_response()
}

async fn api_localsend_discover(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let devices = discover_devices(&st.config).await;
    Json(serde_json::json!({ "ok": true, "devices": devices })).into_response()
}

#[derive(Deserialize)]
struct TestLocalSendBody {
    host: String,
    port: u16,
    scheme: String,
}

async fn api_localsend_test(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<TestLocalSendBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match probe_localsend_device(body.host.trim(), body.port, &body.scheme).await {
        Ok(device) => Json(serde_json::json!({ "ok": true, "device": device })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_bot_discover(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let servers = discover_bot_api_servers().await;
    Json(serde_json::json!({ "ok": true, "servers": servers })).into_response()
}

#[derive(Deserialize)]
struct TestBotBody {
    bot_api_url: String,
    bot_token: String,
    chat_id: String,
}

async fn api_bot_test(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<TestBotBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match test_bot_api_config(&body.bot_api_url, &body.bot_token, &body.chat_id).await {
        Ok(msg) => Json(serde_json::json!({ "ok": true, "message": msg })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_cache_clear(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let freed = st.thumb.clear_cache();
    st.config
        .add_log("INFO", format!("Cleared {} bytes from cache", freed));
    Json(serde_json::json!({ "ok": true, "freed_bytes": freed })).into_response()
}

async fn api_logs(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    Json(serde_json::json!({ "ok": true, "logs": st.config.get_logs() })).into_response()
}

// ============================================================
// Telefy Cloud Drive, Private AES-256 Vault, Files, ZIP, Cleaner & Faces
// ============================================================

#[derive(Deserialize)]
struct DriveFolderQuery {
    token: Option<String>,
    folder_id: Option<String>,
    vault: Option<u8>,
    q: Option<String>,
}

async fn api_drive_folder(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DriveFolderQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let vault_mode = q.vault.unwrap_or(0) == 1;
    let vs = st.drive.vault_status().await;
    if vault_mode && !vs.get("unlocked").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Json(serde_json::json!({
            "ok": true,
            "vault": vs,
            "drive": { "folder": null, "breadcrumbs": [], "subfolders": [], "files": [], "all_folders": [] }
        }))
        .into_response();
    }
    let data = st.drive.list_folder(
        q.folder_id.as_deref().unwrap_or("root"),
        vault_mode,
        q.q.as_deref().unwrap_or(""),
    );
    Json(serde_json::json!({ "ok": true, "vault": vs, "drive": data })).into_response()
}

#[derive(Deserialize)]
struct CreateFolderBody {
    name: String,
    parent_id: Option<String>,
    color: Option<String>,
    create_tg_group: Option<bool>,
}

async fn api_drive_create_folder(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<CreateFolderBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st
        .drive
        .create_folder(
            &body.name,
            body.parent_id,
            body.color.as_deref().unwrap_or("#3b82f6"),
            body.create_tg_group.unwrap_or(false),
        )
        .await
    {
        Ok(folder) => Json(serde_json::json!({ "ok": true, "folder": folder })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct LinkFolderBody {
    peer_id: i64,
    name: String,
    color: Option<String>,
}

async fn api_drive_link_folder(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<LinkFolderBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st
        .drive
        .link_chat_folder(body.peer_id, &body.name, body.color.as_deref().unwrap_or("#8b5cf6"))
    {
        Ok(folder) => Json(serde_json::json!({ "ok": true, "folder": folder })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct UpdateFolderBody {
    id: String,
    name: Option<String>,
    color: Option<String>,
}

async fn api_drive_update_folder(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<UpdateFolderBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.update_folder(&body.id, body.name, body.color) {
        Ok(folder) => Json(serde_json::json!({ "ok": true, "folder": folder })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

async fn api_drive_delete_folder(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<IdBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.delete_folder(&body.id) {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_drive_sync(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.sync_drive_index_to_saved().await {
        Ok(msg_id) => Json(serde_json::json!({ "ok": true, "msg_id": msg_id })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct DriveUploadQuery {
    token: Option<String>,
    folder_id: Option<String>,
    vault: Option<u8>,
    split_mb: Option<u64>,
    rel_path: Option<String>,
}

async fn api_drive_upload(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DriveUploadQuery>,
    mut multipart: Multipart,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let mut base_folder = q.folder_id.unwrap_or_else(|| "root".to_string());
    let encrypt = q.vault.unwrap_or(0) == 1;
    if !encrypt {
        if let Some(ref rel) = q.rel_path {
            let parts: Vec<&str> = rel
                .split(['/', '\\'])
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != ".")
                .collect();
            if parts.len() > 1 {
                for dir_part in &parts[..parts.len() - 1] {
                    if let Ok(fld) = st.drive.ensure_subfolder(dir_part, &base_folder).await {
                        base_folder = fld.id;
                    }
                }
            }
        }
    }
    let mut items = Vec::new();
    while let Ok(Some(mut field)) = multipart.next_field().await {
        let raw_name = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("upload_{}.bin", crate::config::now_secs()));
        let mut target_fld = base_folder.clone();
        let name = if raw_name.contains('/') || raw_name.contains('\\') {
            let segs: Vec<&str> = raw_name
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .collect();
            if !encrypt && segs.len() > 1 {
                for dir_seg in &segs[..segs.len() - 1] {
                    if let Ok(fld) = st.drive.ensure_subfolder(dir_seg, &target_fld).await {
                        target_fld = fld.id;
                    }
                }
            }
            segs.last().copied().unwrap_or("upload.bin").to_string()
        } else {
            raw_name
        };
        let mime = field
            .content_type()
            .unwrap_or_else(|| mime_from_filename(&name))
            .to_string();
        let safe = name.replace(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_'), "_");
        let tmp = st
            .config
            .paths
            .file_cache_dir
            .join(format!("up_{}_{}", crate::config::now_secs(), safe));
        let Ok(mut out) = tokio::fs::File::create(&tmp).await else {
            return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Temp file create error");
        };
        while let Ok(Some(chunk)) = field.chunk().await {
            if out.write_all(&chunk).await.is_err() {
                let _ = tokio::fs::remove_file(&tmp).await;
                return err_json(StatusCode::INTERNAL_SERVER_ERROR, "Disk write error");
            }
        }
        let _ = out.flush().await;
        drop(out);

        let res = st
            .drive
            .upload_to_drive(&tmp, &name, &mime, &target_fld, encrypt, q.split_mb)
            .await;
        let _ = tokio::fs::remove_file(&tmp).await;
        match res {
            Ok(it) => items.push(it),
            Err(e) => return err_json(StatusCode::BAD_GATEWAY, e),
        }
    }
    Json(serde_json::json!({ "ok": true, "items": items })).into_response()
}

#[derive(Deserialize)]
struct DropPathsBody {
    paths: Vec<String>,
    folder_id: Option<String>,
    vault: Option<bool>,
}

async fn api_drive_drop_paths(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<DropPathsBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let paths: Vec<PathBuf> = body.paths.into_iter().map(PathBuf::from).collect();
    match st
        .drive
        .upload_dropped_paths(
            paths,
            body.folder_id.as_deref().unwrap_or("root"),
            body.vault.unwrap_or(false),
        )
        .await
    {
        Ok((files, folders)) => Json(serde_json::json!({
            "ok": true,
            "uploaded_files": files,
            "created_folders": folders,
        }))
        .into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct UploadLocalBody {
    path: String,
    folder_id: Option<String>,
    vault: Option<bool>,
    split_mb: Option<u64>,
}

async fn api_drive_upload_local(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<UploadLocalBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let src = PathBuf::from(&body.path);
    let name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file.bin".to_string());
    let mime = mime_from_filename(&name).to_string();
    match st
        .drive
        .upload_to_drive(
            &src,
            &name,
            &mime,
            body.folder_id.as_deref().unwrap_or("root"),
            body.vault.unwrap_or(false),
            body.split_mb,
        )
        .await
    {
        Ok(item) => Json(serde_json::json!({ "ok": true, "item": item })).into_response(),
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

async fn api_drive_file_stream(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
    Query(q): Query<StreamQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    if let Some(item) = st.drive.get_drive_file(&file_id) {
        if !item.encrypted && !item.msg_ids.is_empty() {
            if let Ok(client) = st.tg.get_client().await {
                if let Ok(docs) = load_doc_parts_by_ids(&st.tg, item.peer_id, &item.msg_ids).await {
                    let disp = if q.download.unwrap_or(false) {
                        format!("attachment; filename=\"{}\"", item.name.replace('"', "_"))
                    } else {
                        format!("inline; filename=\"{}\"", item.name.replace('"', "_"))
                    };
                    return stream_multi_part_documents(client, docs, item.mime, disp, &headers);
                }
            }
        }
    }
    match st.drive.materialize_drive_file(&file_id).await {
        Ok((path, item)) => {
            let len = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(item.size);
            let disp = if q.download.unwrap_or(false) {
                format!("attachment; filename=\"{}\"", item.name.replace('"', "_"))
            } else {
                format!("inline; filename=\"{}\"", item.name.replace('"', "_"))
            };
            serve_file_with_range(&path, len, &item.mime, &disp, &headers).await
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

async fn api_drive_file_save(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.materialize_drive_file(&file_id).await {
        Ok((path, item)) => {
            let p = path.to_string_lossy().to_string();
            let kind = if item.mime.starts_with("image/") {
                "image"
            } else if item.mime.starts_with("video/") {
                "video"
            } else {
                "file"
            }
            .to_string();
            let name = item.name;
            let mime = item.mime;
            let res = tokio::task::spawn_blocking(move || {
                android_bridge::save_file_to_gallery(&p, &name, &mime, &kind)
            })
            .await;
            match res {
                Ok(Ok(saved)) => Json(serde_json::json!({ "ok": true, "saved": saved })).into_response(),
                Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
                Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
            }
        }
        Err(e) => err_json(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct MoveDriveFileBody {
    file_id: String,
    folder_id: String,
}

async fn api_drive_file_move(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<MoveDriveFileBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.move_file(&body.file_id, &body.folder_id) {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct FileIdBody {
    file_id: String,
}

async fn api_drive_file_delete(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<FileIdBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.delete_drive_file(&body.file_id) {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_vault_status(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    Json(serde_json::json!({ "ok": true, "vault": st.drive.vault_status().await })).into_response()
}

#[derive(Deserialize)]
struct VaultUnlockBody {
    password: String,
}

async fn api_vault_unlock(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<VaultUnlockBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.unlock_vault(&body.password).await {
        Ok(_) => Json(serde_json::json!({ "ok": true, "vault": st.drive.vault_status().await })).into_response(),
        Err(e) => err_json(StatusCode::UNAUTHORIZED, e),
    }
}

async fn api_vault_lock(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    st.drive.lock_vault().await;
    Json(serde_json::json!({ "ok": true, "vault": st.drive.vault_status().await })).into_response()
}

async fn api_stars_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    Json(serde_json::json!({
        "ok": true,
        "stars": st.drive.list_stars(),
        "keys": st.drive.starred_keys(),
    }))
    .into_response()
}

async fn api_stars_toggle(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(entry): Json<StarEntry>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.toggle_star(entry) {
        Ok(starred) => Json(serde_json::json!({ "ok": true, "starred": starred })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct FilesListQuery {
    token: Option<String>,
    path: Option<String>,
    q: Option<String>,
}

async fn api_files_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<FilesListQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let dir = q.path.unwrap_or_default();
    let query = q.q.unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || android_bridge::list_local_files(&dir, &query))
        .await;
    match res {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct FileActionBody {
    action: String,
    path: String,
    target: Option<String>,
}

async fn api_files_action(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<FileActionBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let a = body.action.clone();
    let p = body.path.clone();
    let t = body.target.unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || android_bridge::local_file_action(&a, &p, &t)).await;
    match res {
        Ok(Ok(msg)) => {
            if body.action == "delete" {
                st.backup.invalidate_pending_cache().await;
            }
            Json(serde_json::json!({ "ok": true, "result": msg })).into_response()
        }
        Ok(Err(e)) => err_json(StatusCode::BAD_REQUEST, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn api_files_all_access(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    tokio::task::spawn_blocking(android_bridge::request_all_files_access)
        .await
        .ok();
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct PathQuery {
    token: Option<String>,
    path: String,
}

async fn api_files_preview(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let p = q.path.clone();
    match tokio::task::spawn_blocking(move || android_bridge::decode_local_image_jpeg(&p, 640)).await {
        Ok(Ok(bytes)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/jpeg")
            .body(Body::from(bytes))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_zip_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let p = PathBuf::from(&q.path);
    match tokio::task::spawn_blocking(move || drive::list_zip_entries(&p)).await {
        Ok(Ok(entries)) => Json(serde_json::json!({ "ok": true, "entries": entries })).into_response(),
        Ok(Err(e)) => err_json(StatusCode::BAD_REQUEST, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct ZipExtractBody {
    zip_path: String,
    dest_dir: String,
}

async fn api_zip_extract(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<ZipExtractBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let zp = PathBuf::from(&body.zip_path);
    let dd = PathBuf::from(&body.dest_dir);
    match tokio::task::spawn_blocking(move || drive::extract_zip(&zp, &dd)).await {
        Ok(Ok(count)) => Json(serde_json::json!({ "ok": true, "extracted": count })).into_response(),
        Ok(Err(e)) => err_json(StatusCode::BAD_REQUEST, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct ZipCreateBody {
    paths: Vec<String>,
    out_zip: String,
}

async fn api_zip_create(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<ZipCreateBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let srcs: Vec<PathBuf> = body.paths.into_iter().map(PathBuf::from).collect();
    let out = PathBuf::from(&body.out_zip);
    match tokio::task::spawn_blocking(move || drive::create_zip(&srcs, &out)).await {
        Ok(Ok(added)) => Json(serde_json::json!({ "ok": true, "added": added })).into_response(),
        Ok(Err(e)) => err_json(StatusCode::BAD_REQUEST, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn api_cleaner_analyze(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let (uploaded_keys, uploaded_hashes, uploaded_loose_keys) = {
        let st_r = st.config.backup_state.read().unwrap();
        (
            st_r.uploaded_keys.clone(),
            st_r.uploaded_hashes.clone(),
            st_r.uploaded_loose_keys.clone(),
        )
    };
    let (cache_bytes, cache_count) = st.thumb.cache_stats();

    let res = tokio::task::spawn_blocking(move || {
        let mut val = android_bridge::analyze_storage()?;
        let mut backed_up = Vec::new();
        let mut backed_up_bytes = 0u64;
        let mut by_size: HashMap<u64, Vec<serde_json::Value>> = HashMap::new();

        if let Some(cands) = val.get("candidates").and_then(|v| v.as_array()) {
            for c in cands {
                let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let size = c.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let mtime = c.get("date_modified").and_then(|v| v.as_i64()).unwrap_or(0);
                let path = c.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let key = crate::backup::dedup_key(name, size, mtime);
                let is_matched = uploaded_keys.contains(&key)
                    || (!uploaded_loose_keys.is_empty()
                        && uploaded_loose_keys.contains(&crate::backup::loose_key(name, size)))
                    || (!uploaded_hashes.is_empty()
                        && !path.is_empty()
                        && crate::backup::compute_quick_hash(std::path::Path::new(path), size)
                            .is_some_and(|qh| uploaded_hashes.contains(&qh)));
                if is_matched && backed_up.len() < 200 {
                    backed_up_bytes += size;
                    backed_up.push(c.clone());
                }
                if size > 8192 && !path.is_empty() {
                    by_size.entry(size).or_default().push(c.clone());
                }
            }
        }

        let mut duplicates = Vec::new();
        let mut dup_reclaim_bytes = 0u64;
        for (size, group) in by_size {
            if group.len() < 2 {
                continue;
            }
            let mut by_hash: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
            for item in group {
                let p = item.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if let Ok(h) = drive::partial_file_hash(std::path::Path::new(p)) {
                    by_hash.entry(h).or_default().push(item);
                }
            }
            for (_h, dgrp) in by_hash {
                if dgrp.len() >= 2 {
                    dup_reclaim_bytes += size * ((dgrp.len() - 1) as u64);
                    duplicates.push(serde_json::json!({
                        "size": size,
                        "files": dgrp,
                    }));
                    if duplicates.len() >= 30 {
                        break;
                    }
                }
            }
            if duplicates.len() >= 30 {
                break;
            }
        }

        if let Some(obj) = val.as_object_mut() {
            obj.remove("candidates");
            obj.insert("backed_up_files".to_string(), serde_json::json!(backed_up));
            obj.insert("backed_up_bytes".to_string(), serde_json::json!(backed_up_bytes));
            obj.insert("duplicate_groups".to_string(), serde_json::json!(duplicates));
            obj.insert("duplicate_bytes".to_string(), serde_json::json!(dup_reclaim_bytes));
            obj.insert("cache_bytes".to_string(), serde_json::json!(cache_bytes));
            obj.insert("cache_count".to_string(), serde_json::json!(cache_count));
        }
        Ok::<serde_json::Value, String>(val)
    })
    .await;

    match res {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

#[derive(Deserialize)]
struct DeletePathsBody {
    paths: Vec<String>,
}

async fn api_cleaner_delete(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<DeletePathsBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let paths = body.paths;
    let res = tokio::task::spawn_blocking(move || {
        let mut deleted = 0usize;
        let mut failed = 0usize;
        for p in paths {
            if android_bridge::local_file_action("delete", &p, "").is_ok() {
                deleted += 1;
            } else {
                failed += 1;
            }
        }
        (deleted, failed)
    })
    .await;
    st.backup.invalidate_pending_cache().await;
    match res {
        Ok((deleted, failed)) => Json(serde_json::json!({ "ok": true, "deleted": deleted, "failed": failed })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

async fn api_faces_get(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    Json(serde_json::json!({ "ok": true, "groups": st.drive.get_face_groups() })).into_response()
}

#[derive(Deserialize)]
struct ScanFacesBody {
    reset: Option<bool>,
}

async fn api_faces_scan(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    body: Option<Json<ScanFacesBody>>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    let reset = body.and_then(|b| b.reset).unwrap_or(false);
    let already_json = if reset {
        "[]".to_string()
    } else {
        serde_json::to_string(&st.drive.scanned_face_paths()).unwrap_or_else(|_| "[]".to_string())
    };
    let detected_res = tokio::task::spawn_blocking(move || {
        android_bridge::scan_local_faces(&already_json, 120)
    })
    .await;
    let raw = match detected_res {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => return err_json(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    };
    let detections: Vec<drive::DetectedFaceInput> = serde_json::from_str(&raw).unwrap_or_default();
    let count = detections.len();
    match st.drive.merge_detected_faces(detections, reset) {
        Ok(groups) => Json(serde_json::json!({ "ok": true, "new_faces": count, "groups": groups })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct RenameFaceBody {
    id: String,
    name: String,
}

async fn api_faces_rename(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(body): Json<RenameFaceBody>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
    }
    match st.drive.rename_face_group(&body.id, &body.name) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "groups": st.drive.get_face_groups() })).into_response(),
        Err(e) => err_json(StatusCode::BAD_REQUEST, e),
    }
}

#[cfg(test)]
mod stream_tests {
    use super::resolve_part_slice;

    #[test]
    fn virtual_multipart_range_math() {
        let two_gb = 1_900 * 1024 * 1024u64;
        let parts = vec![two_gb, two_gb, 500 * 1024 * 1024];
        // Byte 0 -> Part 0, offset 0
        assert_eq!(resolve_part_slice(&parts, 0, 1023), Some((0, 0, 1024)));
        // Seek across Part 0 -> Part 1 boundary cleanly
        assert_eq!(resolve_part_slice(&parts, two_gb - 100, two_gb + 199), Some((0, two_gb - 100, 300)));
        // Seek directly into Part 2 (>3.8 GB offset!)
        let part2_start = two_gb * 2;
        assert_eq!(resolve_part_slice(&parts, part2_start + 4096, part2_start + 8191), Some((2, 4096, 4096)));
    }
}
