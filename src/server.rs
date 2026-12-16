use crate::android_bridge;
use crate::backup::BackupEngine;
use crate::config::{AppConfig, ConfigStore};
use crate::localsend::{
    discover_bot_api_servers, discover_devices, probe_localsend_device, send_file_localsend,
    test_bot_api_config, LanApiServer,
};
use crate::telegram::{classify_message_media, mime_from_filename, TelegramManager};
use crate::thumb::ThumbEngine;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use grammers_client::media::Media;
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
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
        Ok(auth) => Json(serde_json::json!({ "ok": true, "auth": auth })).into_response(),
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
        Ok(auth) => Json(serde_json::json!({ "ok": true, "auth": auth })).into_response(),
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

            if total == 0 {
                let dl = client.iter_download(&doc);
                let stream = futures_util::stream::unfold(dl, |mut dl| async move {
                    match dl.next().await {
                        Ok(Some(chunk)) => {
                            Some((Ok::<Bytes, std::io::Error>(Bytes::from(chunk)), dl))
                        }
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

            let range = parse_range_header(&headers, total);
            let (status, start, end) = match range {
                Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
                None => (StatusCode::OK, 0, total - 1),
            };
            let len = end - start + 1;

            const CHUNK: u64 = 512 * 1024;
            let skip_chunks = (start / CHUNK) as i32;
            let first_skip = (start % CHUNK) as usize;
            let dl = client
                .iter_download(&doc)
                .chunk_size(CHUNK as i32)
                .skip_chunks(skip_chunks);

            let stream = futures_util::stream::unfold(
                (dl, first_skip, len),
                |(mut dl, mut skip, mut remaining)| async move {
                    loop {
                        if remaining == 0 {
                            return None;
                        }
                        match dl.next().await {
                            Ok(Some(mut chunk)) => {
                                if skip >= chunk.len() {
                                    skip -= chunk.len();
                                    continue;
                                }
                                if skip > 0 {
                                    chunk.drain(..skip);
                                }
                                let take = (chunk.len() as u64).min(remaining) as usize;
                                remaining -= take as u64;
                                chunk.truncate(take);
                                return Some((
                                    Ok::<Bytes, std::io::Error>(Bytes::from(chunk)),
                                    (dl, 0, remaining),
                                ));
                            }
                            Ok(None) => return None,
                            Err(e) => {
                                return Some((
                                    Err(std::io::Error::other(format!("{e}"))),
                                    (dl, 0, 0),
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
    Query(q): Query<TokenQuery>,
) -> Response {
    if !check_auth(&st, &headers, q.token.as_deref()) {
        return unauth_json();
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
