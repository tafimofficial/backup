use crate::platform as android_bridge;
use crate::config::{AppConfig, ConfigStore};
use crate::drive::DriveEngine;
use crate::telegram::TelegramManager;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::stream::FuturesUnordered;
use futures_util::StreamExt;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSendInfo {
    pub alias: String,
    pub version: String,
    pub device_model: Option<String>,
    pub device_type: Option<String>,
    pub fingerprint: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub protocol: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredDevice {
    pub alias: String,
    pub ip: String,
    pub port: u16,
    pub scheme: String,
    pub device_model: String,
    pub fingerprint: String,
    pub kind: String, // "localsend" | "bot_api"
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredBotServer {
    pub url: String,
    pub ip: String,
    pub port: u16,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileMeta {
    id: String,
    file_name: String,
    size: u64,
    file_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PrepareUploadRequest {
    info: LocalSendInfo,
    files: HashMap<String, FileMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrepareUploadResponse {
    session_id: String,
    files: HashMap<String, String>,
}

pub fn device_fingerprint(alias: &str) -> String {
    let mut h = Sha256::new();
    h.update(alias.as_bytes());
    h.update(b"televault-localsend-v2");
    hex::encode(h.finalize())[..32].to_string()
}

pub fn build_lan_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub async fn probe_localsend_device(
    host: &str,
    port: u16,
    scheme: &str,
) -> Result<DiscoveredDevice, String> {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_millis(1200))
        .connect_timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| format!("{e}"))?;

    let scheme_clean = if scheme.eq_ignore_ascii_case("http") {
        "http"
    } else {
        "https"
    };
    let url = format!("{scheme_clean}://{host}:{port}/api/localsend/v2/info");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Probe failed ({url}): {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Device returned status {}", resp.status()));
    }
    let info: LocalSendInfo = resp
        .json()
        .await
        .map_err(|e| format!("Invalid LocalSend response: {e}"))?;
    Ok(DiscoveredDevice {
        alias: info.alias,
        ip: host.to_string(),
        port: info.port.unwrap_or(port),
        scheme: info.protocol.unwrap_or_else(|| scheme_clean.to_string()),
        device_model: info.device_model.unwrap_or_else(|| "Unknown".to_string()),
        fingerprint: info.fingerprint,
        kind: "localsend".to_string(),
    })
}

async fn probe_bot_api_host(ip: &str, port: u16) -> Option<DiscoveredBotServer> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(650))
        .connect_timeout(Duration::from_millis(320))
        .build()
        .ok()?;
    let url = format!("http://{ip}:{port}/bot0:test/getMe");
    let resp = client.get(&url).send().await.ok()?;
    let code = resp.status().as_u16();
    let text = resp.text().await.ok()?;
    // Official Local Telegram Bot API responds with 401/404 JSON {"ok":false,"error_code":...}
    if (code == 401 || code == 404 || code == 400)
        && text.contains("\"ok\"")
        && text.contains("\"error_code\"")
    {
        return Some(DiscoveredBotServer {
            url: format!("http://{ip}:{port}"),
            ip: ip.to_string(),
            port,
            label: format!("Local Telegram Bot API ({ip}:{port})"),
        });
    }
    None
}

pub async fn discover_bot_api_servers() -> Vec<DiscoveredBotServer> {
    let my_ip = android_bridge::get_local_ip();
    let mut found = Vec::new();
    let ports = [8081u16, 8082, 8080, 8000];

    let octets: Vec<&str> = my_ip.split('.').collect();
    if octets.len() == 4 && my_ip != "127.0.0.1" {
        let prefix = format!("{}.{}.{}", octets[0], octets[1], octets[2]);
        let mut tasks = FuturesUnordered::new();
        for i in 1u8..=254 {
            for &port in &ports {
                let ip = format!("{prefix}.{i}");
                tasks.push(async move { probe_bot_api_host(&ip, port).await });
            }
        }
        while let Some(res) = tasks.next().await {
            if let Some(srv) = res {
                found.push(srv);
            }
        }
    } else {
        // Fallback probe localhost if Wi-Fi IP unavailable
        for &port in &ports {
            if let Some(srv) = probe_bot_api_host("127.0.0.1", port).await {
                found.push(srv);
            }
        }
    }

    found.sort_by(|a, b| a.url.cmp(&b.url));
    found
}

pub async fn test_bot_api_config(
    bot_api_url: &str,
    bot_token: &str,
    chat_id: &str,
) -> Result<String, String> {
    let token = bot_token.trim();
    if token.is_empty() {
        return Err("Bot Token is required".to_string());
    }
    let base = if bot_api_url.trim().is_empty() {
        "https://api.telegram.org".to_string()
    } else {
        bot_api_url.trim().trim_end_matches('/').to_string()
    };

    let client = build_lan_http_client(10)?;
    let me_url = format!("{base}/bot{token}/getMe");
    let me_resp = client
        .get(&me_url)
        .send()
        .await
        .map_err(|e| format!("Cannot reach Bot API ({base}): {e}"))?;
    let me_json: serde_json::Value = me_resp
        .json()
        .await
        .map_err(|e| format!("Invalid Bot API response: {e}"))?;
    if !me_json.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let desc = me_json
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("Unauthorized / invalid token");
        return Err(format!("Bot getMe failed: {desc}"));
    }
    let bot_user = me_json["result"]["username"]
        .as_str()
        .unwrap_or("bot");

    let cid = chat_id.trim();
    if cid.is_empty() {
        return Ok(format!("Bot @{bot_user} connected to {base}"));
    }

    let chat_url = format!(
        "{base}/bot{token}/getChat?chat_id={}",
        url::form_urlencoded::byte_serialize(cid.as_bytes()).collect::<String>()
    );
    let chat_resp = client
        .get(&chat_url)
        .send()
        .await
        .map_err(|e| format!("Bot @{bot_user} OK, but getChat failed: {e}"))?;
    let chat_json: serde_json::Value = chat_resp
        .json()
        .await
        .map_err(|e| format!("Invalid getChat response: {e}"))?;
    if !chat_json.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let desc = chat_json
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("Channel not accessible by bot");
        return Err(format!("Bot @{bot_user} connected, but channel error: {desc}"));
    }
    let title = chat_json["result"]["title"]
        .as_str()
        .or_else(|| chat_json["result"]["username"].as_str())
        .unwrap_or(cid);
    Ok(format!("Bot @{bot_user} ready -> Channel: {title}"))
}

pub async fn discover_devices(config: &ConfigStore) -> Vec<DiscoveredDevice> {
    let my_ip = android_bridge::get_local_ip();
    let cfg = config.get_config();
    let my_fp = device_fingerprint(&cfg.localsend_alias);

    let mut found: HashMap<String, DiscoveredDevice> = HashMap::new();

    // 1. UDP Multicast LocalSend v2 discovery (224.0.0.167:53317)
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await {
        let announce = serde_json::json!({
            "alias": cfg.localsend_alias,
            "version": "2.1",
            "deviceModel": config.device_model,
            "deviceType": "mobile",
            "fingerprint": my_fp,
            "port": cfg.local_api_port,
            "protocol": "http",
            "download": false,
            "announce": true
        });
        if let Ok(payload) = serde_json::to_vec(&announce) {
            let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 167)), 53317);
            let _ = sock.send_to(&payload, target).await;
            let mut buf = [0u8; 2048];
            let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
            while tokio::time::Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
                    Ok(Ok((n, src))) => {
                        if let Ok(info) = serde_json::from_slice::<LocalSendInfo>(&buf[..n]) {
                            if info.fingerprint != my_fp {
                                let ip = src.ip().to_string();
                                found.insert(
                                    ip.clone(),
                                    DiscoveredDevice {
                                        alias: info.alias,
                                        ip,
                                        port: info.port.unwrap_or(53317),
                                        scheme: info
                                            .protocol
                                            .unwrap_or_else(|| "https".to_string()),
                                        device_model: info
                                            .device_model
                                            .unwrap_or_else(|| "Device".to_string()),
                                        fingerprint: info.fingerprint,
                                        kind: "localsend".to_string(),
                                    },
                                );
                            }
                        }
                    }
                    _ => break,
                }
            }
        }
    }

    // 2. Fast parallel /24 HTTP(S) probe on port 53317 (works even if router blocks multicast!)
    if let Ok(Ipv4Addr { .. }) = my_ip.parse::<Ipv4Addr>() {
        let octets: Vec<&str> = my_ip.split('.').collect();
        if octets.len() == 4 {
            let prefix = format!("{}.{}.{}", octets[0], octets[1], octets[2]);
            let mut tasks = FuturesUnordered::new();
            for i in 1u8..=254 {
                let ip = format!("{prefix}.{i}");
                if ip == my_ip {
                    continue;
                }
                tasks.push(async move {
                    if let Ok(d) = probe_localsend_device(&ip, 53317, "https").await {
                        return Some(d);
                    }
                    if let Ok(d) = probe_localsend_device(&ip, 53317, "http").await {
                        return Some(d);
                    }
                    None
                });
            }
            while let Some(res) = tasks.next().await {
                if let Some(d) = res {
                    if d.fingerprint != my_fp {
                        found.insert(d.ip.clone(), d);
                    }
                }
            }
        }
    }

    // Also scan for Local Telegram Bot API servers on common Docker ports (8081, 8082, 8080, 8000)
    for bot_srv in discover_bot_api_servers().await {
        let key = format!("{}:{}", bot_srv.ip, bot_srv.port);
        found.entry(key).or_insert(DiscoveredDevice {
            alias: format!("Bot API Server ({}:{})", bot_srv.ip, bot_srv.port),
            ip: bot_srv.ip,
            port: bot_srv.port,
            scheme: "http".to_string(),
            device_model: "Docker / Local Bot API".to_string(),
            fingerprint: bot_srv.url,
            kind: "bot_api".to_string(),
        });
    }

    let mut list: Vec<DiscoveredDevice> = found.into_values().collect();
    list.sort_by(|a, b| a.alias.cmp(&b.alias));
    list
}

pub async fn send_file_localsend(
    cfg: &AppConfig,
    device_model: &str,
    file_path: &Path,
    file_name: &str,
    mime_type: &str,
) -> Result<String, String> {
    let host = cfg.localsend_target_host.trim();
    if host.is_empty() {
        return Err("LocalSend target IP/host is not set in Settings".to_string());
    }
    let port = if cfg.localsend_target_port == 0 {
        53317
    } else {
        cfg.localsend_target_port
    };
    let scheme = if cfg.localsend_target_scheme.eq_ignore_ascii_case("http") {
        "http"
    } else {
        "https"
    };

    let meta = tokio::fs::metadata(file_path)
        .await
        .map_err(|e| format!("Cannot read file: {e}"))?;
    let size = meta.len();
    let fid = "file1".to_string();

    let mut files = HashMap::new();
    files.insert(
        fid.clone(),
        FileMeta {
            id: fid.clone(),
            file_name: file_name.to_string(),
            size,
            file_type: mime_type.to_string(),
            sha256: None,
        },
    );

    let req_body = PrepareUploadRequest {
        info: LocalSendInfo {
            alias: cfg.localsend_alias.clone(),
            version: "2.1".to_string(),
            device_model: Some(device_model.to_string()),
            device_type: Some("mobile".to_string()),
            fingerprint: device_fingerprint(&cfg.localsend_alias),
            port: Some(cfg.local_api_port),
            protocol: Some("http".to_string()),
        },
        files,
    };

    let client = build_lan_http_client(120)?;
    let mut prep_url = format!("{scheme}://{host}:{port}/api/localsend/v2/prepare-upload");
    if !cfg.localsend_pin.trim().is_empty() {
        let pin = url::form_urlencoded::byte_serialize(cfg.localsend_pin.trim().as_bytes())
            .collect::<String>();
        prep_url.push_str(&format!("?pin={pin}"));
    }

    let mut prep_req = client.post(&prep_url).json(&req_body);
    if !cfg.localsend_pin.trim().is_empty() {
        prep_req = prep_req
            .header("Authorization", format!("Bearer {}", cfg.localsend_pin.trim()))
            .header("X-API-Key", cfg.localsend_pin.trim());
    }

    let prep_resp = prep_req
        .send()
        .await
        .map_err(|e| format!("LocalSend prepare failed ({host}:{port}): {e}"))?;
    let status = prep_resp.status();
    if status == reqwest::StatusCode::NO_CONTENT {
        return Ok("Receiver accepted without transfer needed".to_string());
    }
    if !status.is_success() {
        let text = prep_resp.text().await.unwrap_or_default();
        return Err(format!("LocalSend rejected ({status}): {text}"));
    }

    let prep_json: PrepareUploadResponse = prep_resp
        .json()
        .await
        .map_err(|e| format!("Invalid LocalSend prepare response: {e}"))?;
    let token = prep_json
        .files
        .get(&fid)
        .ok_or_else(|| "LocalSend did not return file token".to_string())?;

    let file = tokio::fs::File::open(file_path)
        .await
        .map_err(|e| format!("Cannot open file for streaming: {e}"))?;
    let stream = ReaderStream::with_capacity(file, 256 * 1024);
    let body = reqwest::Body::wrap_stream(stream);

    let upload_url = format!(
        "{scheme}://{host}:{port}/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
        url::form_urlencoded::byte_serialize(prep_json.session_id.as_bytes()).collect::<String>(),
        url::form_urlencoded::byte_serialize(fid.as_bytes()).collect::<String>(),
        url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>(),
    );

    let up_resp = client
        .post(&upload_url)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Length", size.to_string())
        .body(body)
        .send()
        .await
        .map_err(|e| format!("LocalSend upload failed: {e}"))?;

    if !up_resp.status().is_success() {
        let code = up_resp.status();
        let text = up_resp.text().await.unwrap_or_default();
        return Err(format!("LocalSend upload failed ({code}): {text}"));
    }

    Ok(format!("Sent {file_name} to {host}:{port}"))
}

pub async fn is_local_bot_server_reachable(bot_api_url: &str) -> bool {
    let trimmed = bot_api_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let Ok(client) = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_millis(750))
        .connect_timeout(Duration::from_millis(450))
        .build()
    else {
        return false;
    };
    let probe = format!("{trimmed}/bot0:test/getMe");
    match client.get(&probe).send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            code == 401 || code == 404 || code == 400 || code == 200
        }
        Err(_) => false,
    }
}

pub async fn upload_via_bot_api(
    cfg: &AppConfig,
    target_chat_id: Option<i64>,
    file_path: &Path,
    file_name: &str,
    mime_type: &str,
    kind: &str,
    local_server_online: Option<bool>,
) -> Result<String, String> {
    let chat_id = if !cfg.bot_chat_id.trim().is_empty() {
        cfg.bot_chat_id.trim().to_string()
    } else if let Some(id) = target_chat_id {
        id.to_string()
    } else {
        return Err("No target channel/chat ID configured for Bot API".to_string());
    };

    let mode = cfg.bot_route_mode.trim();
    let local_url = cfg.bot_api_url.trim().trim_end_matches('/');
    let local_tok = cfg.bot_token.trim();
    let cloud_tok = cfg.cloud_bot_token.trim();

    let (use_local, token, base, route_label) = match mode {
        "local_only" => {
            if local_tok.is_empty() {
                return Err("Bot #1 (Local) token is empty".to_string());
            }
            let b = if local_url.is_empty() {
                "https://api.telegram.org".to_string()
            } else {
                local_url.to_string()
            };
            (true, local_tok, b, "Local Bot #1")
        }
        "cloud_only" => {
            let tok = if !cloud_tok.is_empty() { cloud_tok } else { local_tok };
            if tok.is_empty() {
                return Err("Bot #2 (Cloud) token is empty".to_string());
            }
            (false, tok, "https://api.telegram.org".to_string(), "Cloud Bot #2")
        }
        _ => {
            // "auto": Prefer Local Bot #1 when Local Server is reachable, else fallback to Cloud Bot #2
            let online = if !local_url.is_empty() && !local_tok.is_empty() {
                match local_server_online {
                    Some(v) => v,
                    None => is_local_bot_server_reachable(local_url).await,
                }
            } else {
                false
            };

            if online {
                (true, local_tok, local_url.to_string(), "Local Bot #1")
            } else if !cloud_tok.is_empty() {
                (false, cloud_tok, "https://api.telegram.org".to_string(), "Cloud Bot #2")
            } else if !local_tok.is_empty() && local_url.is_empty() {
                (false, local_tok, "https://api.telegram.org".to_string(), "Cloud Bot")
            } else {
                return Err(
                    "Local Bot API server unreachable & Cloud Bot #2 token not configured"
                        .to_string(),
                );
            }
        }
    };

    let (method, field) = if cfg.upload_mode == "media" && kind == "photo" {
        ("sendPhoto", "photo")
    } else if cfg.upload_mode == "media" && kind == "video" {
        ("sendVideo", "video")
    } else {
        ("sendDocument", "document")
    };

    let file_meta = tokio::fs::metadata(file_path)
        .await
        .map_err(|e| format!("Open file error: {e}"))?;
    let size = file_meta.len();
    if size == 0 {
        return Err("File is empty".to_string());
    }

    if !use_local && size > 49 * 1024 * 1024 {
        return Err("DEFER:File >49MB requires Local Bot API server".to_string());
    }

    let eff_mime = if mime_type.is_empty() {
        "application/octet-stream"
    } else {
        mime_type
    };
    let client = build_lan_http_client(1800)?;
    let url = format!("{base}/bot{token}/{method}");

    for attempt in 0..4u8 {
        let file = tokio::fs::File::open(file_path)
            .await
            .map_err(|e| format!("Open file error: {e}"))?;
        let stream = ReaderStream::with_capacity(file, 256 * 1024);
        let part = Part::stream_with_length(reqwest::Body::wrap_stream(stream), size)
            .file_name(file_name.to_string())
            .mime_str(eff_mime)
            .map_err(|e| format!("{e}"))?;

        let form = Form::new().text("chat_id", chat_id.clone()).part(field, part);
        let resp = match client.post(&url).multipart(form).send().await {
            Ok(r) => r,
            Err(e) => {
                if attempt < 1 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                return Err(format!("{route_label} request error: {e}"));
            }
        };

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status.as_u16() == 429 {
            let retry_after = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v["parameters"]["retry_after"].as_u64())
                .unwrap_or(25)
                .clamp(2, 120);
            log::warn!(
                "{route_label} hit 429 rate limit on {file_name}; sleeping {}s (attempt {}/4)",
                retry_after + 1,
                attempt + 1
            );
            if attempt >= 3 {
                return Err(format!(
                    "DEFER:{route_label} rate-limited (429), will continue next cycle"
                ));
            }
            tokio::time::sleep(Duration::from_secs(retry_after + 1)).await;
            continue;
        }
        if status.as_u16() >= 500 && attempt < 1 {
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        }
        if !status.is_success() {
            return Err(format!("{route_label} error ({status}): {body}"));
        }

        let msg_id = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["result"]["message_id"].as_i64())
            .map(|id| format!(" (msg #{id})"))
            .unwrap_or_default();
        return Ok(format!("{route_label} • {method}{msg_id}"));
    }

    Err(format!("DEFER:{route_label} rate limit exceeded"))
}

pub async fn upload_to_custom_api(
    cfg: &AppConfig,
    file_path: &Path,
    file_name: &str,
    mime_type: &str,
) -> Result<String, String> {
    let url = cfg.custom_upload_url.trim();
    if url.is_empty() {
        return Err("Custom Upload API URL is not configured in Settings".to_string());
    }

    let file = tokio::fs::File::open(file_path)
        .await
        .map_err(|e| format!("Open file error: {e}"))?;
    let size = file
        .metadata()
        .await
        .map_err(|e| format!("{e}"))?
        .len();
    let stream = ReaderStream::with_capacity(file, 256 * 1024);
    let part = Part::stream_with_length(reqwest::Body::wrap_stream(stream), size)
        .file_name(file_name.to_string())
        .mime_str(if mime_type.is_empty() {
            "application/octet-stream"
        } else {
            mime_type
        })
        .map_err(|e| format!("{e}"))?;

    let form = Form::new()
        .text("filename", file_name.to_string())
        .part("file", part);

    let client = build_lan_http_client(300)?;
    let mut req = client.post(url).multipart(form);
    if !cfg.custom_upload_api_key.trim().is_empty() {
        let key = cfg.custom_upload_api_key.trim();
        req = req
            .header("Authorization", format!("Bearer {key}"))
            .header("X-API-Key", key);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Custom Upload API failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Custom API error ({status}): {text}"));
    }
    Ok(format!("Uploaded {file_name} to custom API"))
}

// ============================================================
// Built-in Local LAN Send / Upload API + LocalSend v2 Receiver
// ============================================================

#[derive(Clone)]
struct LanState {
    config: Arc<ConfigStore>,
    tg: Arc<TelegramManager>,
    drive: Arc<DriveEngine>,
    sessions: Arc<Mutex<HashMap<String, HashMap<String, (String, FileMeta)>>>>,
}

pub struct LanApiServer {
    config: Arc<ConfigStore>,
    tg: Arc<TelegramManager>,
    drive: Arc<DriveEngine>,
    running: Mutex<Option<(u16, JoinHandle<()>)>>,
}

impl LanApiServer {
    pub fn new(config: Arc<ConfigStore>, tg: Arc<TelegramManager>, drive: Arc<DriveEngine>) -> Arc<Self> {
        Arc::new(Self {
            config,
            tg,
            drive,
            running: Mutex::new(None),
        })
    }

    pub async fn sync_with_config(&self) {
        let cfg = self.config.get_config();
        let mut guard = self.running.lock().await;

        if !cfg.local_api_enabled && !cfg.web_access_enabled {
            if let Some((port, handle)) = guard.take() {
                handle.abort();
                self.config
                    .add_log("INFO", format!("Stopped Local LAN API server on :{port}"));
            }
            return;
        }

        let port = if cfg.local_api_port == 0 {
            8787
        } else {
            cfg.local_api_port
        };

        if let Some((cur_port, handle)) = guard.as_ref() {
            if *cur_port == port && !handle.is_finished() {
                return;
            }
        }
        if let Some((_, old)) = guard.take() {
            old.abort();
        }

        let state = LanState {
            config: Arc::clone(&self.config),
            tg: Arc::clone(&self.tg),
            drive: Arc::clone(&self.drive),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        };

        let app = Router::new()
            .route("/", get(lan_web_portal))
            .route("/api/web/drive", get(lan_web_drive))
            .route("/api/web/download/{file_id}", get(lan_web_download))
            .route("/api/web/upload", post(lan_web_upload))
            .route("/api/v1/health", get(lan_health))
            .route("/api/v1/upload", post(lan_upload))
            .route("/api/localsend/v2/info", get(ls_info))
            .route("/api/localsend/v2/prepare-upload", post(ls_prepare))
            .route("/api/localsend/v2/upload", post(ls_upload))
            .layer(DefaultBodyLimit::max(2 * 1024 * 1024 * 1024))
            .with_state(state);

        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                let ip = android_bridge::get_local_ip();
                self.config.add_log(
                    "INFO",
                    format!("Local LAN API server listening on http://{ip}:{port}"),
                );
                let handle = tokio::spawn(async move {
                    let _ = axum::serve(listener, app).await;
                });
                *guard = Some((port, handle));
            }
            Err(e) => {
                self.config.add_log(
                    "ERROR",
                    format!("Failed binding LAN API port {port}: {e}"),
                );
            }
        }
    }
}

fn check_lan_auth(headers: &HeaderMap, key_query: Option<&str>, expected: &str) -> bool {
    if expected.trim().is_empty() {
        return true;
    }
    if let Some(q) = key_query {
        if q == expected {
            return true;
        }
    }
    if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        if v == expected {
            return true;
        }
    }
    if let Some(v) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some(tok) = v.strip_prefix("Bearer ") {
            if tok.trim() == expected {
                return true;
            }
        }
    }
    false
}

#[derive(Deserialize)]
struct LanUploadQuery {
    key: Option<String>,
    forward_tg: Option<bool>,
}

async fn lan_health(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<LanUploadQuery>,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "ok": false, "error": "Invalid API Key" })),
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "alias": cfg.localsend_alias,
            "device": st.config.device_model,
            "ip": android_bridge::get_local_ip(),
            "port": cfg.local_api_port,
        })),
    )
}

async fn lan_upload(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<LanUploadQuery>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "ok": false, "error": "Invalid API Key" })),
        );
    }

    let mut saved = Vec::new();
    while let Ok(Some(mut field)) = multipart.next_field().await {
        let name = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("upload_{}.bin", crate::config::now_secs()));
        let mime = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string();

        let tmp_path = st.config.paths.file_cache_dir.join(format!("lan_{name}"));
        let Ok(mut out) = tokio::fs::File::create(&tmp_path).await else {
            continue;
        };
        while let Ok(Some(chunk)) = field.chunk().await {
            let _ = out.write_all(&chunk).await;
        }
        let _ = out.flush().await;
        drop(out);

        let kind = if mime.starts_with("image/") {
            "image"
        } else if mime.starts_with("video/") {
            "video"
        } else {
            "file"
        };

        let saved_dest = save_received_file(&tmp_path, &name, &mime, kind).await;
        if q.forward_tg.unwrap_or(false) {
            if let Some(chat_id) = cfg.backup_chat_id {
                let _ = st
                    .tg
                    .upload_file_to_channel(
                        chat_id,
                        &tmp_path,
                        &name,
                        &mime,
                        kind,
                        0,
                        0,
                        0,
                        &cfg.upload_mode,
                    )
                    .await;
            }
        }
        let _ = tokio::fs::remove_file(&tmp_path).await;
        saved.push(serde_json::json!({ "name": name, "saved": saved_dest }));
    }

    st.config
        .add_log("INFO", format!("Received {} file(s) via Local API", saved.len()));

    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "files": saved })),
    )
}

async fn ls_info(State(st): State<LanState>) -> impl IntoResponse {
    let cfg = st.config.get_config();
    Json(LocalSendInfo {
        alias: cfg.localsend_alias.clone(),
        version: "2.1".to_string(),
        device_model: Some(st.config.device_model.clone()),
        device_type: Some("mobile".to_string()),
        fingerprint: device_fingerprint(&cfg.localsend_alias),
        port: Some(cfg.local_api_port),
        protocol: Some("http".to_string()),
    })
}

#[derive(Deserialize)]
struct PinQuery {
    pin: Option<String>,
}

async fn ls_prepare(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<PinQuery>,
    Json(req): Json<PrepareUploadRequest>,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !cfg.localsend_pin.trim().is_empty()
        && !check_lan_auth(&headers, q.pin.as_deref(), cfg.localsend_pin.trim())
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "message": "Invalid PIN/Token" })),
        );
    }

    let session_id = format!("tv-{}", crate::config::now_secs());
    let mut tokens = HashMap::new();
    let mut sess_files = HashMap::new();
    for (fid, meta) in req.files {
        let tok = format!("tok-{}-{}", fid, crate::config::now_secs());
        tokens.insert(fid.clone(), tok.clone());
        sess_files.insert(fid, (tok, meta));
    }
    st.sessions.lock().await.insert(session_id.clone(), sess_files);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "sessionId": session_id,
            "files": tokens,
        })),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LsUploadQuery {
    session_id: String,
    file_id: String,
    token: String,
}

async fn ls_upload(
    State(st): State<LanState>,
    Query(q): Query<LsUploadQuery>,
    body: Body,
) -> impl IntoResponse {
    let meta_opt = {
        let guard = st.sessions.lock().await;
        guard
            .get(&q.session_id)
            .and_then(|files| files.get(&q.file_id))
            .filter(|(tok, _)| tok == &q.token)
            .map(|(_, m)| m.clone())
    };

    let Some(meta) = meta_opt else {
        return StatusCode::FORBIDDEN;
    };

    let tmp_path = st
        .config
        .paths
        .file_cache_dir
        .join(format!("ls_{}_{}", q.session_id, meta.file_name));
    let Ok(mut out) = tokio::fs::File::create(&tmp_path).await else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };

    let mut stream = body.into_data_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        let bytes: Bytes = chunk;
        if out.write_all(&bytes).await.is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
    let _ = out.flush().await;
    drop(out);

    let kind = if meta.file_type.starts_with("image/") {
        "image"
    } else if meta.file_type.starts_with("video/") {
        "video"
    } else {
        "file"
    };
    let _ = save_received_file(&tmp_path, &meta.file_name, &meta.file_type, kind).await;
    let _ = tokio::fs::remove_file(&tmp_path).await;
    st.config
        .add_log("INFO", format!("LocalSend received {}", meta.file_name));
    StatusCode::OK
}

async fn save_received_file(tmp_path: &PathBuf, name: &str, mime: &str, kind: &str) -> String {
    let p = tmp_path.to_string_lossy().to_string();
    let n = name.to_string();
    let m = mime.to_string();
    let k = kind.to_string();
    tokio::task::spawn_blocking(move || {
        android_bridge::save_file_to_gallery(&p, &n, &m, &k)
            .unwrap_or_else(|e| format!("Saved locally ({e})"))
    })
    .await
    .unwrap_or_default()
}

#[derive(Deserialize)]
struct WebDriveQuery {
    key: Option<String>,
    folder_id: Option<String>,
    q: Option<String>,
}

async fn lan_web_portal(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<WebDriveQuery>,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !cfg.web_access_enabled {
        return (
            StatusCode::FORBIDDEN,
            Html("<h3>Cross-Device Web Access is disabled. Enable it in TeleVault Settings.</h3>".to_string()),
        )
            .into_response();
    }
    if !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return (
            StatusCode::UNAUTHORIZED,
            Html("<h3>Unauthorized</h3><p>Open using the full URL with ?key=... from TeleVault Settings.</p>".to_string()),
        )
            .into_response();
    }
    let key_js = q.key.unwrap_or_default();
    let html = WEB_PORTAL_HTML.replace("{{WEB_KEY}}", &key_js);
    Html(html).into_response()
}

async fn lan_web_drive(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<WebDriveQuery>,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !cfg.web_access_enabled || !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "ok": false }))).into_response();
    }
    let data = st.drive.list_folder(
        q.folder_id.as_deref().unwrap_or("root"),
        false,
        q.q.as_deref().unwrap_or(""),
    );
    Json(serde_json::json!({ "ok": true, "drive": data })).into_response()
}

async fn lan_web_download(
    State(st): State<LanState>,
    headers: HeaderMap,
    AxumPath(file_id): AxumPath<String>,
    Query(q): Query<WebDriveQuery>,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !cfg.web_access_enabled || !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match st.drive.materialize_drive_file(&file_id).await {
        Ok((path, item)) => match tokio::fs::File::open(&path).await {
            Ok(f) => {
                let stream = ReaderStream::new(f);
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, item.mime)
                    .header(
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{}\"", item.name.replace('"', "_")),
                    )
                    .body(Body::from_stream(stream))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
            }
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        },
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

async fn lan_web_upload(
    State(st): State<LanState>,
    headers: HeaderMap,
    Query(q): Query<WebDriveQuery>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let cfg = st.config.get_config();
    if !cfg.web_access_enabled || !check_lan_auth(&headers, q.key.as_deref(), &cfg.local_api_key) {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "ok": false }))).into_response();
    }
    let folder_id = q.folder_id.unwrap_or_else(|| "root".to_string());
    let mut uploaded = Vec::new();
    while let Ok(Some(mut field)) = multipart.next_field().await {
        let raw_name = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("web_{}.bin", crate::config::now_secs()));
        let mut target_fld = folder_id.clone();
        let name = if raw_name.contains('/') || raw_name.contains('\\') {
            let segs: Vec<&str> = raw_name.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
            if segs.len() > 1 {
                for d in &segs[..segs.len() - 1] {
                    if let Ok(fld) = st.drive.ensure_subfolder(d, &target_fld).await {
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
            .unwrap_or("application/octet-stream")
            .to_string();
        let tmp = st.config.paths.file_cache_dir.join(format!("webup_{name}"));
        if let Ok(mut out) = tokio::fs::File::create(&tmp).await {
            while let Ok(Some(chunk)) = field.chunk().await {
                let _ = out.write_all(&chunk).await;
            }
            let _ = out.flush().await;
            drop(out);
            if let Ok(item) = st
                .drive
                .upload_to_drive(&tmp, &name, &mime, &target_fld, false, None)
                .await
            {
                uploaded.push(item);
            }
            let _ = tokio::fs::remove_file(&tmp).await;
        }
    }
    Json(serde_json::json!({ "ok": true, "uploaded": uploaded })).into_response()
}

const WEB_PORTAL_HTML: &str = r####"<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>TeleVault Web Portal</title>
<style>
body{margin:0;font-family:system-ui,-apple-system,sans-serif;background:#0a0e17;color:#eef3ff;padding:18px;max-width:860px;margin:auto}
.top{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;margin-bottom:16px}
.card{background:#121929;border:1px solid #24304a;border-radius:14px;padding:16px;margin-bottom:14px}
.drop{border:2px dashed #3b82f6;border-radius:12px;padding:24px;text-align:center;cursor:pointer;margin-bottom:14px}
.row{display:flex;justify-content:space-between;align-items:center;padding:10px 6px;border-bottom:1px solid #1d273c;gap:10px}
.btn{background:#3b82f6;color:#fff;border:0;border-radius:10px;padding:8px 14px;font-weight:600;cursor:pointer;text-decoration:none}
.btn.ghost{background:#1d273c}
.muted{color:#8fa1c2;font-size:13px}
</style></head><body>
<div class="top"><h2>TeleVault Cross-Device Web</h2><span id="status" class="muted">Connected via Wi-Fi</span></div>
<div class="drop" id="drop"><b>Drop files here or click to upload to current folder</b><input id="fi" type="file" multiple style="display:none"></div>
<div class="card"><div id="crumbs" style="margin-bottom:10px"></div><div id="list">Loading...</div></div>
<script>
var KEY="{{WEB_KEY}}",CUR="root";
function load(fid){CUR=fid||"root";fetch("/api/web/drive?key="+encodeURIComponent(KEY)+"&folder_id="+encodeURIComponent(CUR)).then(r=>r.json()).then(d=>{
if(!d.ok){document.getElementById("list").textContent="Error";return;}
var dr=d.drive;
document.getElementById("crumbs").innerHTML=(dr.breadcrumbs||[]).map(c=>'<button class="btn ghost" style="margin-right:6px" onclick="load(\''+c.id+'\')">'+c.name+'</button>').join("");
var html=(dr.subfolders||[]).map(f=>'<div class="row"><div>📁 <b>'+f.name+'</b></div><button class="btn ghost" onclick="load(\''+f.id+'\')">Open</button></div>').join("");
html+=(dr.files||[]).map(f=>'<div class="row"><div>📄 <b>'+f.name+'</b> <span class="muted">('+(f.size/1048576).toFixed(2)+' MB'+(f.is_split?' • Split':'')+')</span></div><a class="btn" href="/api/web/download/'+f.id+'?key='+encodeURIComponent(KEY)+'">Download</a></div>').join("");
document.getElementById("list").innerHTML=html||'<p class="muted">Empty folder.</p>';
});}
var drop=document.getElementById("drop"),fi=document.getElementById("fi");
drop.onclick=()=>fi.click();
drop.ondragover=e=>{e.preventDefault();drop.style.background="#16223a";};
drop.ondragleave=()=>drop.style.background="";
drop.ondrop=e=>{e.preventDefault();drop.style.background="";sendFiles(e.dataTransfer.files);};
fi.onchange=()=>sendFiles(fi.files);
function sendFiles(files){if(!files||!files.length)return;var fd=new FormData();for(var i=0;i<files.length;i++)fd.append("file",files[i]);
document.getElementById("status").textContent="Uploading...";
fetch("/api/web/upload?key="+encodeURIComponent(KEY)+"&folder_id="+encodeURIComponent(CUR),{method:"POST",body:fd}).then(r=>r.json()).then(()=>{document.getElementById("status").textContent="Uploaded!";load(CUR);});}
load("root");
</script></body></html>"####;
