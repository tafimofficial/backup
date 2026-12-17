mod backup;
pub mod config;
pub mod drive;
mod localsend;
#[cfg(target_os = "android")]
#[path = "android_bridge.rs"]
mod platform;
#[cfg(not(target_os = "android"))]
#[path = "win_bridge.rs"]
pub mod platform;
mod server;
mod session;
mod telegram;
mod thumb;

use crate::backup::BackupEngine;
use crate::config::ConfigStore;
use crate::drive::DriveEngine;
use crate::localsend::LanApiServer;
use crate::server::{start_local_server, AppState};
use crate::telegram::TelegramManager;
use crate::thumb::ThumbEngine;
use rand::Rng;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(not(target_os = "android"))]
pub struct DesktopHandle {
    pub rt: tokio::runtime::Runtime,
    pub port: u16,
    pub token: String,
    pub tg: Arc<TelegramManager>,
    pub drive: Arc<DriveEngine>,
    pub backup: Arc<BackupEngine>,
    pub config: Arc<ConfigStore>,
}

#[cfg(not(target_os = "android"))]
pub fn start_desktop_engine(
    data_dir: PathBuf,
    cache_dir: PathBuf,
    device_model: String,
) -> Result<DesktopHandle, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| format!("Failed starting Tokio runtime: {e}"))?;

    let cfg = ConfigStore::load(data_dir, cache_dir, device_model, 34);
    let tg = TelegramManager::new(Arc::clone(&cfg));
    let thumb = ThumbEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let backup = BackupEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let drive = DriveEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let lan = LanApiServer::new(Arc::clone(&cfg), Arc::clone(&tg), Arc::clone(&drive));

    let token: String = rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();

    let state = AppState {
        config: Arc::clone(&cfg),
        tg: Arc::clone(&tg),
        thumb,
        backup: Arc::clone(&backup),
        drive: Arc::clone(&drive),
        lan: Arc::clone(&lan),
        auth_token: token.clone(),
        port: 0,
    };

    let port = rt.block_on(async {
        let port = start_local_server(state).await?;
        lan.sync_with_config().await;
        backup.start_background_loop();
        Ok::<u16, String>(port)
    })?;

    cfg.add_log("INFO", format!("TeleVault Desktop engine ready on 127.0.0.1:{port}"));

    Ok(DesktopHandle {
        rt,
        port,
        token,
        tg,
        drive,
        backup,
        config: cfg,
    })
}

#[cfg(not(target_os = "android"))]
impl DesktopHandle {
    pub fn flush(&self) {
        self.tg.session.flush_if_dirty();
        let _ = self.config.save_backup_state();
    }
}

#[cfg(target_os = "android")]
use jni::objects::{JClass, JObject, JString};
#[cfg(target_os = "android")]
use jni::sys::jint;
#[cfg(target_os = "android")]
use jni::JNIEnv;
#[cfg(target_os = "android")]
use std::sync::OnceLock;

#[cfg(target_os = "android")]
struct RuntimeHolder {
    rt: tokio::runtime::Runtime,
    port: u16,
    token: String,
    backup: Arc<BackupEngine>,
    tg: Arc<TelegramManager>,
}

#[cfg(target_os = "android")]
static CORE: OnceLock<RuntimeHolder> = OnceLock::new();

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeInit(
    mut env: JNIEnv,
    _cls: JClass,
    bridge_obj: JObject,
    data_dir: JString,
    cache_dir: JString,
    device_model: JString,
    sdk_int: jint,
) -> jint {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("TeleVaultRust"),
    );

    if let Ok(vm) = env.get_java_vm() {
        if let Ok(global_ref) = env.new_global_ref(bridge_obj) {
            platform::register_bridge(vm, global_ref);
        }
    }

    if let Some(existing) = CORE.get() {
        return existing.port as jint;
    }

    let data_dir_str: String = env
        .get_string(&data_dir)
        .map(|s| s.into())
        .unwrap_or_else(|_| "/data/local/tmp".to_string());
    let cache_dir_str: String = env
        .get_string(&cache_dir)
        .map(|s| s.into())
        .unwrap_or_else(|_| "/data/local/tmp".to_string());
    let device_str: String = env
        .get_string(&device_model)
        .map(|s| s.into())
        .unwrap_or_else(|_| "Android".to_string());

    // Keep thread count lean (3 workers) for low-end RAM & battery efficiency
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .expect("failed to start tokio runtime");

    let cfg = ConfigStore::load(
        PathBuf::from(data_dir_str),
        PathBuf::from(cache_dir_str),
        device_str,
        sdk_int,
    );
    let tg = TelegramManager::new(Arc::clone(&cfg));
    let thumb = ThumbEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let backup = BackupEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let drive = DriveEngine::new(Arc::clone(&cfg), Arc::clone(&tg));
    let lan = LanApiServer::new(Arc::clone(&cfg), Arc::clone(&tg), Arc::clone(&drive));

    let token: String = rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();

    let state = AppState {
        config: Arc::clone(&cfg),
        tg: Arc::clone(&tg),
        thumb,
        backup: Arc::clone(&backup),
        drive: Arc::clone(&drive),
        lan: Arc::clone(&lan),
        auth_token: token.clone(),
        port: 0,
    };

    let port = rt.block_on(async {
        let port = start_local_server(state)
            .await
            .expect("local server failed to bind");
        lan.sync_with_config().await;
        backup.start_background_loop();
        let initial_cfg = cfg.get_config();
        if initial_cfg.backup_enabled {
            platform::set_backup_service_state(
                true,
                "Auto-Backup active",
                initial_cfg.backup_interval_mins,
                &initial_cfg.upload_network,
                initial_cfg.silent_background,
            );
        }
        port
    });

    cfg.add_log("INFO", format!("TeleVault Rust engine ready on 127.0.0.1:{port}"));

    let _ = CORE.set(RuntimeHolder {
        rt,
        port,
        token,
        backup,
        tg,
    });

    CORE.get().map(|h| h.port as jint).unwrap_or(-1)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeGetAuthToken<'a>(
    env: JNIEnv<'a>,
    _cls: JClass<'a>,
) -> JString<'a> {
    let tok = CORE.get().map(|h| h.token.as_str()).unwrap_or("");
    env.new_string(tok).unwrap_or_else(|_| JObject::null().into())
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeNotifyNewMedia(
    _env: JNIEnv,
    _cls: JClass,
) {
    if let Some(h) = CORE.get() {
        h.backup.trigger_scan();
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeTriggerBackupScan(
    _env: JNIEnv,
    _cls: JClass,
) {
    if let Some(h) = CORE.get() {
        h.backup.trigger_scan();
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeRunBackupSyncBlocking(
    _env: JNIEnv,
    _cls: JClass,
) {
    if let Some(h) = CORE.get() {
        h.rt.block_on(h.backup.sync_once(false));
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_televault_app_NativeBridge_nativeFlush(
    _env: JNIEnv,
    _cls: JClass,
) {
    if let Some(h) = CORE.get() {
        h.tg.session.flush_if_dirty();
        h.rt.spawn(async move {});
    }
}
