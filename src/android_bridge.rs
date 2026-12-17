use jni::objects::{GlobalRef, JByteArray, JObject, JString, JValue};
use jni::JavaVM;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

static JVM: OnceLock<JavaVM> = OnceLock::new();
static BRIDGE: OnceLock<GlobalRef> = OnceLock::new();

pub fn register_bridge(vm: JavaVM, bridge: GlobalRef) {
    let _ = JVM.set(vm);
    let _ = BRIDGE.set(bridge);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceMediaItem {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub date_modified: i64,
    pub kind: String, // "photo" | "video"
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
}

impl Default for DevicePermissionState {
    fn default() -> Self {
        Self {
            has_media: false,
            has_notifications: false,
            has_all_files: false,
            sdk_int: 0,
            wifi_connected: false,
            local_ip: "127.0.0.1".to_string(),
        }
    }
}

fn with_bridge<F, T>(f: F) -> Result<T, String>
where
    F: FnOnce(&mut jni::JNIEnv<'_>, &JObject<'_>) -> Result<T, String>,
{
    let vm = JVM.get().ok_or_else(|| "JavaVM not initialized".to_string())?;
    let bridge = BRIDGE
        .get()
        .ok_or_else(|| "NativeBridge object not registered".to_string())?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("JNI attach failed: {e}"))?;
    f(&mut env, bridge.as_obj())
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
    let json_str = with_bridge(|env, obj| {
        let res = env
            .call_method(
                obj,
                "scanDeviceMediaExtended",
                "(ZZZZ)Ljava/lang/String;",
                &[
                    JValue::Bool(if include_photos { 1 } else { 0 }),
                    JValue::Bool(if include_videos { 1 } else { 0 }),
                    JValue::Bool(if include_audio { 1 } else { 0 }),
                    JValue::Bool(if include_docs { 1 } else { 0 }),
                ],
            )
            .map_err(|e| format!("scanDeviceMediaExtended JNI error: {e}"))?;
        let jstr = JString::from(
            res.l()
                .map_err(|e| format!("scanDeviceMedia return cast error: {e}"))?,
        );
        if jstr.is_null() {
            return Ok("[]".to_string());
        }
        let s: String = env
            .get_string(&jstr)
            .map_err(|e| format!("get_string error: {e}"))?
            .into();
        Ok(s)
    })?;

    serde_json::from_str::<Vec<DeviceMediaItem>>(&json_str)
        .map_err(|e| format!("parse scanDeviceMedia json error: {e}"))
}

pub fn get_network_type() -> String {
    with_bridge(|env, obj| {
        let res = env
            .call_method(obj, "getNetworkType", "()Ljava/lang/String;", &[])
            .map_err(|e| format!("{e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("none".to_string());
        }
        let s: String = env.get_string(&jstr).map_err(|e| format!("{e}"))?.into();
        Ok(s)
    })
    .unwrap_or_else(|_| "none".to_string())
}

pub fn is_wifi_connected() -> bool {
    get_network_type() == "wifi"
}

pub fn get_local_ip() -> String {
    with_bridge(|env, obj| {
        let res = env
            .call_method(obj, "getLocalIpAddress", "()Ljava/lang/String;", &[])
            .map_err(|e| format!("{e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("127.0.0.1".to_string());
        }
        let s: String = env.get_string(&jstr).map_err(|e| format!("{e}"))?.into();
        Ok(s)
    })
    .unwrap_or_else(|_| "127.0.0.1".to_string())
}

pub fn get_device_status() -> DevicePermissionState {
    let fallback = DevicePermissionState::default();
    let json_str = with_bridge(|env, obj| {
        let res = env
            .call_method(obj, "getDeviceStatusJson", "()Ljava/lang/String;", &[])
            .map_err(|e| format!("{e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("{}".to_string());
        }
        let s: String = env.get_string(&jstr).map_err(|e| format!("{e}"))?.into();
        Ok(s)
    });
    match json_str {
        Ok(s) => serde_json::from_str(&s).unwrap_or(fallback),
        Err(_) => fallback,
    }
}

pub fn request_permissions() {
    let _ = with_bridge(|env, obj| {
        env.call_method(obj, "requestPermissions", "()V", &[])
            .map_err(|e| format!("{e}"))?;
        Ok(())
    });
}

pub fn request_all_files_access() {
    let _ = with_bridge(|env, obj| {
        env.call_method(obj, "requestAllFilesAccess", "()V", &[])
            .map_err(|e| format!("{e}"))?;
        Ok(())
    });
}

pub fn request_battery_unrestricted() {
    let _ = with_bridge(|env, obj| {
        env.call_method(obj, "requestBatteryUnrestricted", "()V", &[])
            .map_err(|e| format!("{e}"))?;
        Ok(())
    });
}

pub fn set_backup_service_state(
    enabled: bool,
    status_text: &str,
    interval_mins: u64,
    upload_network: &str,
    silent: bool,
) {
    let status = status_text.to_string();
    let net = upload_network.to_string();
    let mins = interval_mins.clamp(1, 1440) as i32;
    let _ = with_bridge(|env, obj| {
        let jstatus = env
            .new_string(&status)
            .map_err(|e| format!("new_string error: {e}"))?;
        let jnet = env
            .new_string(&net)
            .map_err(|e| format!("new_string error: {e}"))?;
        env.call_method(
            obj,
            "setBackupServiceState",
            "(ZLjava/lang/String;ILjava/lang/String;Z)V",
            &[
                JValue::Bool(if enabled { 1 } else { 0 }),
                JValue::Object(&jstatus),
                JValue::Int(mins),
                JValue::Object(&jnet),
                JValue::Bool(if silent { 1 } else { 0 }),
            ],
        )
        .map_err(|e| format!("{e}"))?;
        Ok(())
    });
}

pub fn extract_video_thumbnail_from_url(url: &str, token: &str) -> Result<Vec<u8>, String> {
    let url = url.to_string();
    let token = token.to_string();
    with_bridge(|env, obj| {
        let jurl = env.new_string(&url).map_err(|e| format!("{e}"))?;
        let jtok = env.new_string(&token).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "extractVideoThumbnail",
                "(Ljava/lang/String;Ljava/lang/String;)[B",
                &[JValue::Object(&jurl), JValue::Object(&jtok)],
            )
            .map_err(|e| format!("extractVideoThumbnail JNI error: {e}"))?;
        let obj_arr = res.l().map_err(|e| format!("{e}"))?;
        if obj_arr.is_null() {
            return Err("No video frame extracted".to_string());
        }
        let jarr = JByteArray::from(obj_arr);
        let bytes = env
            .convert_byte_array(jarr)
            .map_err(|e| format!("convert_byte_array error: {e}"))?;
        if bytes.is_empty() {
            return Err("Empty video thumbnail".to_string());
        }
        Ok(bytes)
    })
}

pub fn save_file_to_gallery(
    local_path: &str,
    file_name: &str,
    mime_type: &str,
    kind: &str,
) -> Result<String, String> {
    let local_path = local_path.to_string();
    let file_name = file_name.to_string();
    let mime_type = mime_type.to_string();
    let kind = kind.to_string();
    with_bridge(|env, obj| {
        let jpath = env.new_string(&local_path).map_err(|e| format!("{e}"))?;
        let jname = env.new_string(&file_name).map_err(|e| format!("{e}"))?;
        let jmime = env.new_string(&mime_type).map_err(|e| format!("{e}"))?;
        let jkind = env.new_string(&kind).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "saveToPublicStorage",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[
                    JValue::Object(&jpath),
                    JValue::Object(&jname),
                    JValue::Object(&jmime),
                    JValue::Object(&jkind),
                ],
            )
            .map_err(|e| format!("saveToPublicStorage JNI error: {e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Err("Failed to save file".to_string());
        }
        let out: String = env.get_string(&jstr).map_err(|e| format!("{e}"))?.into();
        if let Some(err) = out.strip_prefix("ERR:") {
            Err(err.to_string())
        } else {
            Ok(out)
        }
    })
}

pub fn list_local_files(dir_path: &str, query: &str) -> Result<serde_json::Value, String> {
    let dir = dir_path.to_string();
    let q = query.to_string();
    let raw = with_bridge(|env, obj| {
        let jdir = env.new_string(&dir).map_err(|e| format!("{e}"))?;
        let jq = env.new_string(&q).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "listLocalFiles",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&jdir), JValue::Object(&jq)],
            )
            .map_err(|e| format!("listLocalFiles error: {e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("{}".to_string());
        }
        Ok(env.get_string(&jstr).map_err(|e| format!("{e}"))?.into())
    })?;
    serde_json::from_str(&raw).map_err(|e| format!("{e}"))
}

pub fn local_file_action(action: &str, src_path: &str, target: &str) -> Result<String, String> {
    let a = action.to_string();
    let s = src_path.to_string();
    let t = target.to_string();
    let out = with_bridge(|env, obj| {
        let ja = env.new_string(&a).map_err(|e| format!("{e}"))?;
        let js = env.new_string(&s).map_err(|e| format!("{e}"))?;
        let jt = env.new_string(&t).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "localFileAction",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&ja), JValue::Object(&js), JValue::Object(&jt)],
            )
            .map_err(|e| format!("localFileAction error: {e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("ERR:Null response".to_string());
        }
        Ok(env.get_string(&jstr).map_err(|e| format!("{e}"))?.into())
    })?;
    if let Some(err) = out.strip_prefix("ERR:") {
        Err(err.to_string())
    } else {
        Ok(out.strip_prefix("OK:").unwrap_or(&out).to_string())
    }
}

pub fn analyze_storage() -> Result<serde_json::Value, String> {
    let raw = with_bridge(|env, obj| {
        let res = env
            .call_method(obj, "analyzeStorage", "()Ljava/lang/String;", &[])
            .map_err(|e| format!("analyzeStorage error: {e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("{}".to_string());
        }
        Ok(env.get_string(&jstr).map_err(|e| format!("{e}"))?.into())
    })?;
    serde_json::from_str(&raw).map_err(|e| format!("{e}"))
}

pub fn decode_local_image_jpeg(path: &str, max_dim: i32) -> Result<Vec<u8>, String> {
    let p = path.to_string();
    with_bridge(|env, obj| {
        let jp = env.new_string(&p).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "decodeLocalImageJpeg",
                "(Ljava/lang/String;I)[B",
                &[JValue::Object(&jp), JValue::Int(max_dim)],
            )
            .map_err(|e| format!("{e}"))?;
        let arr = res.l().map_err(|e| format!("{e}"))?;
        if arr.is_null() {
            return Err("Decode failed".to_string());
        }
        let jarr = JByteArray::from(arr);
        env.convert_byte_array(jarr).map_err(|e| format!("{e}"))
    })
}

pub fn scan_local_faces(scanned_json: &str, max_new: i32) -> Result<String, String> {
    let sj = scanned_json.to_string();
    with_bridge(|env, obj| {
        let jsj = env.new_string(&sj).map_err(|e| format!("{e}"))?;
        let res = env
            .call_method(
                obj,
                "scanLocalFaces",
                "(Ljava/lang/String;I)Ljava/lang/String;",
                &[JValue::Object(&jsj), JValue::Int(max_new)],
            )
            .map_err(|e| format!("scanLocalFaces error: {e}"))?;
        let jstr = JString::from(res.l().map_err(|e| format!("{e}"))?);
        if jstr.is_null() {
            return Ok("[]".to_string());
        }
        Ok(env.get_string(&jstr).map_err(|e| format!("{e}"))?.into())
    })
}
