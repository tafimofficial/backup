#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::Arc;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon, WindowBuilder};
use televault_core::start_desktop_engine;
use wry::{DragDropEvent, WebViewBuilder};

#[derive(Debug)]
enum UserEvent {
    DragEnter,
    DragLeave,
    DropPaths(Vec<PathBuf>),
}

fn app_dirs() -> (PathBuf, PathBuf) {
    let local_app = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("AppData")
                .join("Local")
        });
    let root = local_app.join("TeleVault");
    (root.join("data"), root.join("cache"))
}

fn make_app_icon() -> Option<Icon> {
    let w = 64u32;
    let h = 64u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            // Rounded square mask
            let dx = (fx - 0.5).abs();
            let dy = (fy - 0.5).abs();
            if dx > 0.45 && dy > 0.45 {
                let corner = ((dx - 0.35).max(0.0).powi(2) + (dy - 0.35).max(0.0).powi(2)).sqrt();
                if corner > 0.14 {
                    continue;
                }
            }
            // Blue -> Indigo gradient background
            let mut r = (42.0 + (99.0 - 42.0) * (fx + fy) * 0.5) as u8;
            let mut g = (171.0 + (102.0 - 171.0) * (fx + fy) * 0.5) as u8;
            let mut b = (238.0 + (241.0 - 238.0) * (fx + fy) * 0.5) as u8;
            // Minimal white cloud/vault chevron mark in center
            let cx = fx - 0.5;
            let cy = fy - 0.52;
            let in_cloud = (cx * cx + cy * cy) < 0.055
                || ((cx + 0.13).powi(2) + (cy - 0.05).powi(2)) < 0.025
                || ((cx - 0.13).powi(2) + (cy - 0.05).powi(2)) < 0.025
                || (cy > 0.0 && cy < 0.16 && cx.abs() < 0.22);
            if in_cloud {
                r = 255;
                g = 255;
                b = 255;
            }
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }
    Icon::from_rgba(rgba, w, h).ok()
}

fn enable_dark_titlebar(hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let val: i32 = 1;
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(hwnd_raw as *mut core::ffi::c_void),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

fn bring_existing_to_front() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let mname: Vec<u16> = "Local\\TeleVaultDesktopSingleInstance\0"
        .encode_utf16()
        .collect();
    unsafe {
        let _ = CreateMutexW(None, false, PCWSTR(mname.as_ptr()));
        if windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS {
            let title: Vec<u16> = "TeleVault Cloud\0".encode_utf16().collect();
            if let Ok(hwnd) = FindWindowW(None, PCWSTR(title.as_ptr())) {
                if !hwnd.0.is_null() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            return true;
        }
    }
    false
}

fn main() {
    if bring_existing_to_front() {
        return;
    }

    let (data_dir, cache_dir) = app_dirs();
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".to_string());
    let engine = match start_desktop_engine(data_dir, cache_dir, host_name) {
        Ok(h) => Arc::new(h),
        Err(err) => {
            use windows::core::PCWSTR;
            use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
            let msg: Vec<u16> = format!("TeleVault failed to start:\n{err}\0")
                .encode_utf16()
                .collect();
            let cap: Vec<u16> = "TeleVault Error\0".encode_utf16().collect();
            unsafe {
                let _ = MessageBoxW(
                    None,
                    PCWSTR(msg.as_ptr()),
                    PCWSTR(cap.as_ptr()),
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut wb = WindowBuilder::new()
        .with_title("TeleVault Cloud")
        .with_inner_size(tao::dpi::LogicalSize::new(1180.0, 760.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(820.0, 560.0));
    if let Some(ico) = make_app_icon() {
        wb = wb.with_window_icon(Some(ico));
    }
    let window = wb.build(&event_loop).expect("Failed building desktop window");
    enable_dark_titlebar(window.hwnd() as isize);

    let url = format!("http://127.0.0.1:{}/", engine.port);
    let drop_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_url(&url)
        .with_drag_drop_handler(move |ev| {
            match ev {
                DragDropEvent::Enter { .. } => {
                    let _ = drop_proxy.send_event(UserEvent::DragEnter);
                }
                DragDropEvent::Leave => {
                    let _ = drop_proxy.send_event(UserEvent::DragLeave);
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = drop_proxy.send_event(UserEvent::DragLeave);
                    if !paths.is_empty() {
                        let _ = drop_proxy.send_event(UserEvent::DropPaths(paths));
                    }
                }
                _ => {}
            }
            true
        })
        .build(&window)
        .expect("Failed creating Edge WebView2");

    let eng_close = Arc::clone(&engine);
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                eng_close.flush();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::DragEnter) => {
                let _ = webview.evaluate_script("window.__tvDragOverlay && window.__tvDragOverlay(true);");
            }
            Event::UserEvent(UserEvent::DragLeave) => {
                let _ = webview.evaluate_script("window.__tvDragOverlay && window.__tvDragOverlay(false);");
            }
            Event::UserEvent(UserEvent::DropPaths(paths)) => {
                let strs: Vec<String> = paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                if let Ok(json_arr) = serde_json::to_string(&strs) {
                    let script = format!("window.__tvDesktopDrop && window.__tvDesktopDrop({json_arr});");
                    let _ = webview.evaluate_script(&script);
                }
            }
            _ => {}
        }
    });
}
