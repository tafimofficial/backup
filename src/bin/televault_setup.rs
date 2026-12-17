#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use flate2::read::DeflateDecoder;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, GetStockObject, SetBkColor, SetTextColor,
    DEFAULT_CHARSET, DEFAULT_GUI_FONT, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY,
    HBRUSH, HFONT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_PROGRESS_CLASS, INITCOMMONCONTROLSEX, PBM_SETPOS, PBM_SETRANGE,
    PROGRESS_CLASSW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHBrowseForFolderW, SHGetPathFromIDListW, ShellExecuteW, ShellLink,
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem,
    GetMessageW, GetSystemMetrics, GetWindowTextW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage, BM_GETCHECK,
    BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, ES_AUTOHSCROLL, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLORSTATIC, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const PAYLOAD_DEFLATE: &[u8] = include_bytes!("../../target/release/televault_desktop.deflate");
const ICON_BYTES: &[u8] = include_bytes!("../../target/release/televault.ico");

const APP_NAME: &str = "TeleVault Cloud";
const APP_VERSION: &str = "1.2.0";
const APP_PUBLISHER: &str = "TeleVault";
const UNINSTALL_REG_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\TeleVault";
const RUN_REG_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const CREATE_NO_WINDOW: u32 = 0x08000000;

const IDC_PATH_EDIT: i32 = 101;
const IDC_BROWSE_BTN: i32 = 102;
const IDC_CHK_DESKTOP: i32 = 103;
const IDC_CHK_STARTMENU: i32 = 104;
const IDC_CHK_STARTUP: i32 = 105;
const IDC_CHK_WIPE_DATA: i32 = 106;
const IDC_PROGRESS: i32 = 107;
const IDC_STATUS: i32 = 108;
const IDC_ACTION_BTN: i32 = 109;
const IDC_CANCEL_BTN: i32 = 110;
const IDC_CHK_LAUNCH: i32 = 111;

const WM_SETUP_PROGRESS: u32 = WM_APP + 1;
const WM_SETUP_DONE: u32 = WM_APP + 2;
const WM_SETUP_ERR: u32 = WM_APP + 3;

static UNINSTALL_MODE: AtomicBool = AtomicBool::new(false);
static DONE_STATE: AtomicBool = AtomicBool::new(false);
static BUSY_STATE: AtomicBool = AtomicBool::new(false);
static mut TITLE_FONT: isize = 0;
static mut UI_FONT: isize = 0;
static mut BG_BRUSH: isize = 0;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn default_install_dir() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"));
    local.join("Programs").join("TeleVault")
}

fn data_dir() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"));
    local.join("TeleVault")
}

fn desktop_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"))
        .join("Desktop")
}

fn start_menu_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(default_install_dir)
        .join("Microsoft\\Windows\\Start Menu\\Programs\\TeleVault")
}

fn read_installed_dir_from_reg() -> Option<PathBuf> {
    let key_w = to_wide(UNINSTALL_REG_KEY);
    let val_w = to_wide("InstallLocation");
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_w.as_ptr()), Some(0), KEY_READ, &mut hkey).is_ok() {
            let mut buf = [0u8; 1024];
            let mut len = buf.len() as u32;
            let mut rtype = REG_SZ;
            let res = RegQueryValueExW(
                hkey,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut rtype),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            );
            let _ = RegCloseKey(hkey);
            if res.is_ok() && len >= 2 {
                let u16s: Vec<u16> = buf[..(len as usize)]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&ch| ch != 0)
                    .collect();
                let s = String::from_utf16_lossy(&u16s);
                if !s.trim().is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
    }
    None
}

fn reg_set_sz(hkey: HKEY, name: &str, value: &str) {
    let name_w = to_wide(name);
    let val_w = to_wide(value);
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2) };
    unsafe {
        let _ = RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), Some(0), REG_SZ, Some(bytes));
    }
}

fn reg_set_dword(hkey: HKEY, name: &str, value: u32) {
    let name_w = to_wide(name);
    let bytes = value.to_le_bytes();
    unsafe {
        let _ = RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), Some(0), REG_DWORD, Some(&bytes));
    }
}

fn create_shortcut(target: &Path, args: &str, link_path: &Path, icon_path: &Path, desc: &str) -> Result<(), String> {
    if let Some(parent) = link_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("COM ShellLink error: {e}"))?;
        let target_h = HSTRING::from(target.to_string_lossy().as_ref());
        let args_h = HSTRING::from(args);
        let icon_h = HSTRING::from(icon_path.to_string_lossy().as_ref());
        let desc_h = HSTRING::from(desc);
        let work_h = HSTRING::from(
            target
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        let _ = shell_link.SetPath(&target_h);
        if !args.is_empty() {
            let _ = shell_link.SetArguments(&args_h);
        }
        let _ = shell_link.SetWorkingDirectory(&work_h);
        let _ = shell_link.SetIconLocation(&icon_h, 0);
        let _ = shell_link.SetDescription(&desc_h);

        let pf: IPersistFile = shell_link.cast().map_err(|e| format!("IPersistFile error: {e}"))?;
        let link_h = HSTRING::from(link_path.to_string_lossy().as_ref());
        let res = pf.Save(&link_h, true);
        CoUninitialize();
        res.map_err(|e| format!("Save shortcut error: {e}"))
    }
}

fn kill_running_televault() {
    let _ = Command::new("taskkill")
        .args(["/IM", "TeleVault.exe", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    std::thread::sleep(std::time::Duration::from_millis(350));
}

fn perform_install(
    hwnd: HWND,
    install_dir: PathBuf,
    make_desktop: bool,
    make_startmenu: bool,
    make_startup: bool,
) -> Result<(), String> {
    let send_prog = |pct: usize, msg: &str| {
        let w = Box::into_raw(Box::new(msg.to_string()));
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_SETUP_PROGRESS, WPARAM(pct), LPARAM(w as isize));
        }
    };

    send_prog(10, "Stopping any running TeleVault instance...");
    kill_running_televault();

    send_prog(22, "Preparing install directory...");
    fs::create_dir_all(&install_dir).map_err(|e| format!("Cannot create directory: {e}"))?;

    send_prog(40, "Extracting TeleVault.exe (Rust Native Desktop)...");
    let exe_path = install_dir.join("TeleVault.exe");
    {
        let mut decoder = DeflateDecoder::new(PAYLOAD_DEFLATE);
        let mut out_file = File::create(&exe_path).map_err(|e| format!("Write TeleVault.exe failed: {e}"))?;
        let mut buf = [0u8; 65536];
        loop {
            let n = decoder.read(&mut buf).map_err(|e| format!("Decompress error: {e}"))?;
            if n == 0 {
                break;
            }
            out_file.write_all(&buf[..n]).map_err(|e| format!("{e}"))?;
        }
        out_file.flush().map_err(|e| format!("{e}"))?;
    }

    send_prog(65, "Writing application icon & built-in Uninstaller...");
    let ico_path = install_dir.join("televault.ico");
    fs::write(&ico_path, ICON_BYTES).map_err(|e| format!("Write icon failed: {e}"))?;

    let uninstaller_path = install_dir.join("Uninstall.exe");
    let self_exe = std::env::current_exe().map_err(|e| format!("{e}"))?;
    if self_exe != uninstaller_path {
        fs::copy(&self_exe, &uninstaller_path).map_err(|e| format!("Copy Uninstall.exe failed: {e}"))?;
    }

    send_prog(80, "Creating Windows shortcuts...");
    if make_startmenu {
        let sm = start_menu_dir();
        let _ = create_shortcut(
            &exe_path,
            "",
            &sm.join("TeleVault Cloud.lnk"),
            &ico_path,
            "TeleVault Cloud Drive & Auto-Backup",
        );
        let _ = create_shortcut(
            &uninstaller_path,
            "--uninstall",
            &sm.join("Uninstall TeleVault.lnk"),
            &ico_path,
            "Uninstall TeleVault Cloud",
        );
    }
    if make_desktop {
        let _ = create_shortcut(
            &exe_path,
            "",
            &desktop_dir().join("TeleVault Cloud.lnk"),
            &ico_path,
            "TeleVault Cloud Drive & Auto-Backup",
        );
    }

    send_prog(92, "Registering in Windows Installed Apps (Add/Remove Programs)...");
    let size_kb = (fs::metadata(&exe_path).map(|m| m.len()).unwrap_or(5_800_000) / 1024) as u32 + 1024;
    let reg_w = to_wide(UNINSTALL_REG_KEY);
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(reg_w.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            reg_set_sz(hkey, "DisplayName", APP_NAME);
            reg_set_sz(hkey, "DisplayVersion", APP_VERSION);
            reg_set_sz(hkey, "Publisher", APP_PUBLISHER);
            reg_set_sz(hkey, "InstallLocation", &install_dir.to_string_lossy());
            reg_set_sz(hkey, "DisplayIcon", &ico_path.to_string_lossy());
            reg_set_sz(hkey, "UninstallString", &format!("\"{}\" --uninstall", uninstaller_path.to_string_lossy()));
            reg_set_sz(hkey, "QuietUninstallString", &format!("\"{}\" --uninstall --quiet", uninstaller_path.to_string_lossy()));
            reg_set_dword(hkey, "EstimatedSize", size_kb);
            reg_set_dword(hkey, "NoModify", 1);
            reg_set_dword(hkey, "NoRepair", 1);
            let _ = RegCloseKey(hkey);
        }

        let run_w = to_wide(RUN_REG_KEY);
        let mut rhkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(run_w.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut rhkey,
            None,
        )
        .is_ok()
        {
            if make_startup {
                reg_set_sz(rhkey, "TeleVault", &format!("\"{}\"", exe_path.to_string_lossy()));
            } else {
                let vn = to_wide("TeleVault");
                let _ = RegDeleteValueW(rhkey, PCWSTR(vn.as_ptr()));
            }
            let _ = RegCloseKey(rhkey);
        }
    }

    send_prog(100, "Installation complete!");
    Ok(())
}

fn perform_uninstall(hwnd: Option<HWND>, wipe_data: bool) -> Result<PathBuf, String> {
    if let Some(h) = hwnd {
        let w = Box::into_raw(Box::new("Stopping TeleVault...".to_string()));
        unsafe { let _ = PostMessageW(Some(h), WM_SETUP_PROGRESS, WPARAM(25), LPARAM(w as isize)); }
    }
    kill_running_televault();

    let install_dir = read_installed_dir_from_reg().unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(default_install_dir)
    });

    if let Some(h) = hwnd {
        let w = Box::into_raw(Box::new("Removing registry keys & shortcuts...".to_string()));
        unsafe { let _ = PostMessageW(Some(h), WM_SETUP_PROGRESS, WPARAM(55), LPARAM(w as isize)); }
    }

    unsafe {
        let un_w = to_wide(UNINSTALL_REG_KEY);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(un_w.as_ptr()));
        let run_w = to_wide(RUN_REG_KEY);
        let mut rhkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(run_w.as_ptr()), Some(0), KEY_WRITE, &mut rhkey).is_ok() {
            let vn = to_wide("TeleVault");
            let _ = RegDeleteValueW(rhkey, PCWSTR(vn.as_ptr()));
            let _ = RegCloseKey(rhkey);
        }
    }

    let _ = fs::remove_file(desktop_dir().join("TeleVault Cloud.lnk"));
    let _ = fs::remove_dir_all(start_menu_dir());

    if let Some(h) = hwnd {
        let w = Box::into_raw(Box::new("Removing application files...".to_string()));
        unsafe { let _ = PostMessageW(Some(h), WM_SETUP_PROGRESS, WPARAM(85), LPARAM(w as isize)); }
    }

    let _ = fs::remove_file(install_dir.join("TeleVault.exe"));
    let _ = fs::remove_file(install_dir.join("televault.ico"));
    if wipe_data {
        let _ = fs::remove_dir_all(data_dir());
    }

    if let Some(h) = hwnd {
        let w = Box::into_raw(Box::new("TeleVault uninstalled!".to_string()));
        unsafe { let _ = PostMessageW(Some(h), WM_SETUP_PROGRESS, WPARAM(100), LPARAM(w as isize)); }
    }
    Ok(install_dir)
}

fn schedule_self_cleanup(install_dir: &Path) {
    if let Ok(self_exe) = std::env::current_exe() {
        if self_exe.starts_with(install_dir) {
            let cmd_line = format!(
                "/C ping -n 3 127.0.0.1 >nul & del /F /Q \"{}\" & rmdir /Q \"{}\"",
                self_exe.to_string_lossy(),
                install_dir.to_string_lossy()
            );
            let _ = Command::new("cmd.exe")
                .raw_arg(&cmd_line)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }
}

fn get_ctrl_text(hwnd: HWND, id: i32) -> String {
    unsafe {
        if let Ok(ctrl) = GetDlgItem(Some(hwnd), id) {
            let mut buf = [0u16; 1024];
            let n = GetWindowTextW(ctrl, &mut buf);
            if n > 0 {
                return String::from_utf16_lossy(&buf[..n as usize]);
            }
        }
    }
    String::new()
}

fn is_checked(hwnd: HWND, id: i32) -> bool {
    unsafe {
        if let Ok(ctrl) = GetDlgItem(Some(hwnd), id) {
            return SendMessageW(ctrl, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0 == 1;
        }
    }
    false
}

unsafe fn set_ctrl_font(ctrl: HWND, bold: bool) {
    unsafe {
        let f = if bold && TITLE_FONT != 0 {
            HFONT(TITLE_FONT as *mut core::ffi::c_void)
        } else if UI_FONT != 0 {
            HFONT(UI_FONT as *mut core::ffi::c_void)
        } else {
            HFONT(GetStockObject(DEFAULT_GUI_FONT).0)
        };
        let _ = SendMessageW(ctrl, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
    }
}

unsafe fn make_ctrl(
    parent: HWND,
    cls: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: i32,
    bold: bool,
) -> HWND {
    unsafe {
        let cw = to_wide(cls);
        let tw = to_wide(text);
        let res = CreateWindowExW(
            Default::default(),
            PCWSTR(cw.as_ptr()),
            PCWSTR(tw.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
            x,
            y,
            w,
            h,
            Some(parent),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(id as isize as *mut core::ffi::c_void)),
            None,
            None,
        )
        .unwrap_or_default();
        set_ctrl_font(res, bold);
        res
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let face = to_wide("Segoe UI");
                let f_ui = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(0), 0, PCWSTR(face.as_ptr()));
                let f_title = CreateFontW(-22, 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), FONT_QUALITY(0), 0, PCWSTR(face.as_ptr()));
                UI_FONT = f_ui.0 as isize;
                TITLE_FONT = f_title.0 as isize;
                BG_BRUSH = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00F5F2EE)).0 as isize;

                let is_un = UNINSTALL_MODE.load(Ordering::Relaxed);
                if is_un {
                    let inst = read_installed_dir_from_reg().unwrap_or_else(default_install_dir);
                    make_ctrl(hwnd, "STATIC", "Uninstall TeleVault Cloud", 0, 22, 18, 440, 30, 0, true);
                    make_ctrl(
                        hwnd,
                        "STATIC",
                        &format!("Remove TeleVault Cloud from:\n{}", inst.to_string_lossy()),
                        0,
                        22,
                        56,
                        440,
                        38,
                        0,
                        false,
                    );
                    make_ctrl(
                        hwnd,
                        "BUTTON",
                        "Also delete saved login session, cache & uploaded backup records",
                        BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
                        22,
                        108,
                        440,
                        24,
                        IDC_CHK_WIPE_DATA,
                        false,
                    );
                    make_ctrl(hwnd, "STATIC", "Ready to uninstall.", 0, 22, 165, 440, 22, IDC_STATUS, false);
                    let pb_cls: String = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
                    let pb = make_ctrl(hwnd, &pb_cls, "", 0, 22, 192, 440, 20, IDC_PROGRESS, false);
                    let _ = SendMessageW(pb, PBM_SETRANGE, Some(WPARAM(0)), Some(LPARAM(100 << 16)));
                    make_ctrl(hwnd, "BUTTON", "Uninstall", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 250, 240, 102, 34, IDC_ACTION_BTN, false);
                    make_ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 360, 240, 102, 34, IDC_CANCEL_BTN, false);
                } else {
                    make_ctrl(hwnd, "STATIC", "TeleVault Cloud Setup (v1.1.0)", 0, 22, 16, 440, 30, 0, true);
                    make_ctrl(hwnd, "STATIC", "Native Rust Telegram Cloud Drive, Private Vault & Auto-Backup", 0, 22, 48, 440, 22, 0, false);
                    make_ctrl(hwnd, "STATIC", "Destination Folder:", 0, 22, 82, 200, 20, 0, false);
                    let def_dir = default_install_dir().to_string_lossy().to_string();
                    make_ctrl(hwnd, "EDIT", &def_dir, WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32, 22, 104, 350, 26, IDC_PATH_EDIT, false);
                    make_ctrl(hwnd, "BUTTON", "Browse...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 378, 103, 84, 28, IDC_BROWSE_BTN, false);

                    let c1 = make_ctrl(hwnd, "BUTTON", "Create Desktop shortcut", BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, 22, 142, 220, 22, IDC_CHK_DESKTOP, false);
                    let c2 = make_ctrl(hwnd, "BUTTON", "Add Start Menu & Uninstaller shortcuts", BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, 22, 168, 300, 22, IDC_CHK_STARTMENU, false);
                    let _c3 = make_ctrl(hwnd, "BUTTON", "Start TeleVault automatically with Windows", BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, 22, 194, 320, 22, IDC_CHK_STARTUP, false);
                    let _ = SendMessageW(c1, BM_SETCHECK, Some(WPARAM(1)), Some(LPARAM(0)));
                    let _ = SendMessageW(c2, BM_SETCHECK, Some(WPARAM(1)), Some(LPARAM(0)));

                    make_ctrl(hwnd, "STATIC", "Ready to install.", 0, 22, 228, 440, 20, IDC_STATUS, false);
                    let pb_cls: String = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
                    let pb = make_ctrl(hwnd, &pb_cls, "", 0, 22, 252, 440, 20, IDC_PROGRESS, false);
                    let _ = SendMessageW(pb, PBM_SETRANGE, Some(WPARAM(0)), Some(LPARAM(100 << 16)));

                    let c4 = make_ctrl(hwnd, "BUTTON", "Launch TeleVault after install", BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0, 22, 286, 220, 24, IDC_CHK_LAUNCH, false);
                    let _ = SendMessageW(c4, BM_SETCHECK, Some(WPARAM(1)), Some(LPARAM(0)));
                    make_ctrl(hwnd, "BUTTON", "Install", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 250, 284, 102, 34, IDC_ACTION_BTN, false);
                    make_ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 360, 284, 102, 34, IDC_CANCEL_BTN, false);
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC => {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut core::ffi::c_void);
                SetBkColor(hdc, windows::Win32::Foundation::COLORREF(0x00F5F2EE));
                SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x001E1E1E));
                LRESULT(BG_BRUSH)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xffff) as i32;
                if id == IDC_CANCEL_BTN {
                    if !BUSY_STATE.load(Ordering::Relaxed) {
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                if id == IDC_BROWSE_BTN {
                    let mut buf = [0u16; 260];
                    let title = to_wide("Choose TeleVault installation folder");
                    let bi = BROWSEINFOW {
                        hwndOwner: hwnd,
                        lpszTitle: PCWSTR(title.as_ptr()),
                        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
                        ..Default::default()
                    };
                    let pidl = SHBrowseForFolderW(&bi);
                    if !pidl.is_null() {
                        if SHGetPathFromIDListW(pidl, &mut buf).as_bool() {
                            let s = String::from_utf16_lossy(&buf.iter().copied().take_while(|&c| c != 0).collect::<Vec<u16>>());
                            if !s.is_empty() {
                                let p = PathBuf::from(s).join("TeleVault");
                                if let Ok(ed) = GetDlgItem(Some(hwnd), IDC_PATH_EDIT) {
                                    let pw = to_wide(&p.to_string_lossy());
                                    let _ = SetWindowTextW(ed, PCWSTR(pw.as_ptr()));
                                }
                            }
                        }
                        CoTaskMemFree(Some(pidl as *const core::ffi::c_void));
                    }
                    return LRESULT(0);
                }
                if id == IDC_ACTION_BTN {
                    if DONE_STATE.load(Ordering::Relaxed) {
                        if !UNINSTALL_MODE.load(Ordering::Relaxed) && is_checked(hwnd, IDC_CHK_LAUNCH) {
                            let dir = PathBuf::from(get_ctrl_text(hwnd, IDC_PATH_EDIT));
                            let exe = dir.join("TeleVault.exe");
                            let op = to_wide("open");
                            let ep = to_wide(&exe.to_string_lossy());
                            let wd = to_wide(&dir.to_string_lossy());
                            let _ = ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(ep.as_ptr()), None, PCWSTR(wd.as_ptr()), SW_SHOWNORMAL);
                        }
                        let _ = DestroyWindow(hwnd);
                        return LRESULT(0);
                    }
                    if BUSY_STATE.swap(true, Ordering::SeqCst) {
                        return LRESULT(0);
                    }
                    if let Ok(b) = GetDlgItem(Some(hwnd), IDC_ACTION_BTN) { let _ = EnableWindow(b, false); }
                    if let Ok(b) = GetDlgItem(Some(hwnd), IDC_CANCEL_BTN) { let _ = EnableWindow(b, false); }

                    let hwnd_raw = hwnd.0 as isize;
                    if UNINSTALL_MODE.load(Ordering::Relaxed) {
                        let wipe = is_checked(hwnd, IDC_CHK_WIPE_DATA);
                        std::thread::spawn(move || {
                            let h = HWND(hwnd_raw as *mut core::ffi::c_void);
                            match perform_uninstall(Some(h), wipe) {
                                Ok(inst_dir) => {
                                    schedule_self_cleanup(&inst_dir);
                                    let _ = PostMessageW(Some(h), WM_SETUP_DONE, WPARAM(0), LPARAM(0));
                                }
                                Err(e) => {
                                    let p = Box::into_raw(Box::new(e));
                                    let _ = PostMessageW(Some(h), WM_SETUP_ERR, WPARAM(0), LPARAM(p as isize));
                                }
                            }
                        });
                    } else {
                        let dir = PathBuf::from(get_ctrl_text(hwnd, IDC_PATH_EDIT));
                        let dsk = is_checked(hwnd, IDC_CHK_DESKTOP);
                        let sm = is_checked(hwnd, IDC_CHK_STARTMENU);
                        let st = is_checked(hwnd, IDC_CHK_STARTUP);
                        std::thread::spawn(move || {
                            let h = HWND(hwnd_raw as *mut core::ffi::c_void);
                            match perform_install(h, dir, dsk, sm, st) {
                                Ok(_) => {
                                    let _ = PostMessageW(Some(h), WM_SETUP_DONE, WPARAM(0), LPARAM(0));
                                }
                                Err(e) => {
                                    let p = Box::into_raw(Box::new(e));
                                    let _ = PostMessageW(Some(h), WM_SETUP_ERR, WPARAM(0), LPARAM(p as isize));
                                }
                            }
                        });
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETUP_PROGRESS => {
                if let Ok(pb) = GetDlgItem(Some(hwnd), IDC_PROGRESS) {
                    let _ = SendMessageW(pb, PBM_SETPOS, Some(wparam), Some(LPARAM(0)));
                }
                if lparam.0 != 0 {
                    let s = Box::from_raw(lparam.0 as *mut String);
                    if let Ok(st) = GetDlgItem(Some(hwnd), IDC_STATUS) {
                        let sw = to_wide(&s);
                        let _ = SetWindowTextW(st, PCWSTR(sw.as_ptr()));
                    }
                }
                LRESULT(0)
            }
            WM_SETUP_DONE => {
                BUSY_STATE.store(false, Ordering::SeqCst);
                DONE_STATE.store(true, Ordering::SeqCst);
                if let Ok(b) = GetDlgItem(Some(hwnd), IDC_ACTION_BTN) {
                    let lbl = to_wide("Finish");
                    let _ = SetWindowTextW(b, PCWSTR(lbl.as_ptr()));
                    let _ = EnableWindow(b, true);
                }
                LRESULT(0)
            }
            WM_SETUP_ERR => {
                BUSY_STATE.store(false, Ordering::SeqCst);
                if let Ok(b) = GetDlgItem(Some(hwnd), IDC_ACTION_BTN) { let _ = EnableWindow(b, true); }
                if let Ok(b) = GetDlgItem(Some(hwnd), IDC_CANCEL_BTN) { let _ = EnableWindow(b, true); }
                if lparam.0 != 0 {
                    let s = Box::from_raw(lparam.0 as *mut String);
                    let ew = to_wide(&s);
                    let cap = to_wide("Setup Error");
                    let _ = MessageBoxW(Some(hwnd), PCWSTR(ew.as_ptr()), PCWSTR(cap.as_ptr()), MB_OK | MB_ICONERROR);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if !BUSY_STATE.load(Ordering::Relaxed) {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if UI_FONT != 0 { let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(UI_FONT as *mut core::ffi::c_void)); }
                if TITLE_FONT != 0 { let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(TITLE_FONT as *mut core::ffi::c_void)); }
                if BG_BRUSH != 0 { let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(BG_BRUSH as *mut core::ffi::c_void)); }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn main() {
    let exe_lower = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    let args: Vec<String> = std::env::args().collect();
    let is_un = exe_lower.contains("uninstall") || args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/uninstall"));
    let quiet = args.iter().any(|a| a.eq_ignore_ascii_case("--quiet") || a.eq_ignore_ascii_case("/S"));
    UNINSTALL_MODE.store(is_un, Ordering::Relaxed);

    if quiet {
        if is_un {
            if let Ok(dir) = perform_uninstall(None, false) {
                schedule_self_cleanup(&dir);
            }
        } else {
            let dir = default_install_dir();
            let dummy = HWND::default();
            let _ = perform_install(dummy, dir, true, true, false);
        }
        return;
    }

    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls_name = to_wide("TeleVaultSetupWindowClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: HBRUSH((BG_BRUSH) as *mut core::ffi::c_void),
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let w = 490;
        let h = if is_un { 320 } else { 365 };
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sx - w) / 2).max(20);
        let y = ((sy - h) / 2).max(20);

        let title = to_wide(if is_un { "Uninstall TeleVault Cloud" } else { "TeleVault Cloud Setup v1.2.0" });
        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("Failed creating setup window");

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if DONE_STATE.load(Ordering::Relaxed) && is_un {
        let m = to_wide("TeleVault Cloud has been completely uninstalled.");
        let c = to_wide("Uninstall Complete");
        unsafe { let _ = MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(c.as_ptr()), MB_OK | MB_ICONINFORMATION); }
    }
}
