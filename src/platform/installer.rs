use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{Interface, PCWSTR, w};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
    SW_SHOWNORMAL,
};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl, ServiceFailureActions,
    ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::config::service_data_dir;
use crate::model::{APP_NAME, APP_VERSION};
use crate::platform::autostart;
use crate::platform::shell::CREATE_NO_WINDOW;
use crate::platform::{broadcast_quit, to_wide};
use crate::service::{SERVICE_DESCRIPTION, SERVICE_DISPLAY_NAME, SERVICE_NAME};

pub const INSTALL_DIR: &str = r"C:\Program Files\SearchFile";
pub const INSTALL_EXE: &str = r"C:\Program Files\SearchFile\SearchFile.exe";
const START_MENU_LNK: &str =
    r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\SearchFile.lnk";
const UNINSTALL_REG_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SearchFile";

pub fn is_installed() -> bool {
    Path::new(INSTALL_EXE).exists()
}

pub fn is_running_from_install_dir() -> bool {
    let Ok(cur) = std::env::current_exe() else {
        return false;
    };
    let cur_norm = cur
        .canonicalize()
        .unwrap_or(cur)
        .to_string_lossy()
        .to_ascii_lowercase();
    let dst_norm = Path::new(INSTALL_EXE)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(INSTALL_EXE))
        .to_string_lossy()
        .to_ascii_lowercase();
    cur_norm == dst_norm
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

pub fn relaunch_elevated(arg: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    relaunch_exe_elevated(&exe.to_string_lossy(), arg)
}

pub fn relaunch_exe_elevated(exe_path: &str, arg: &str) -> Result<(), String> {
    let exe_w = to_wide(exe_path);
    let arg_w = to_wide(arg);
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(arg_w.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err("Đã hủy yêu cầu cấp quyền Administrator (UAC).".into());
    }
    Ok(())
}

pub fn show_message_box(title: &str, text: &str, is_error: bool) {
    let t = to_wide(title);
    let m = to_wide(text);
    let flags = MB_OK | if is_error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), flags);
    }
}

pub fn ask_yes_no(title: &str, text: &str) -> bool {
    let t = to_wide(title);
    let m = to_wide(text);
    let res = unsafe {
        MessageBoxW(
            None,
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    res == IDYES
}

pub fn run_install() {
    if !is_elevated() {
        if let Err(e) = relaunch_elevated("--install") {
            show_message_box(APP_NAME, &e, true);
        }
        return;
    }

    match install_inner() {
        Ok(()) => {
            show_message_box(
                "Cài đặt SearchFile thành công",
                "SearchFile đã được cài đặt thành công và đang chạy dưới dạng Windows Service.\n\n• Nhấn Ctrl + Space bất cứ lúc nào để mở thanh tìm kiếm.\n• Ứng dụng tự khởi động ngầm cùng Windows.\n• Có thể gỡ cài đặt trong Windows Settings → Apps → Installed apps.",
                false,
            );
        }
        Err(e) => {
            show_message_box("Lỗi cài đặt SearchFile", &format!("Không thể cài đặt:\n{e}"), true);
        }
    }
}

fn install_inner() -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;

    // 1. Gracefully close running UI agent(s) & stop existing service
    broadcast_quit();
    stop_service_if_running();
    std::thread::sleep(Duration::from_millis(700));

    // 2. Copy binary into C:\Program Files\SearchFile\SearchFile.exe
    std::fs::create_dir_all(INSTALL_DIR).map_err(|e| format!("Tạo thư mục cài đặt: {e}"))?;
    let dest = Path::new(INSTALL_EXE);
    if !is_running_from_install_dir() {
        copy_with_retry(&current_exe, dest)?;
    }

    // 3. Create or update Windows Service
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::ALL_ACCESS)
        .map_err(|e| format!("Mở ServiceManager: {e}"))?;

    let svc_info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: PathBuf::from(INSTALL_EXE),
        launch_arguments: vec![OsString::from("--service")],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };

    let service = match manager.open_service(SERVICE_NAME, ServiceAccess::ALL_ACCESS) {
        Ok(existing) => {
            existing
                .change_config(&svc_info)
                .map_err(|e| format!("Cập nhật cấu hình Service: {e}"))?;
            existing
        }
        Err(_) => manager
            .create_service(&svc_info, ServiceAccess::ALL_ACCESS)
            .map_err(|e| format!("Tạo Windows Service: {e}"))?,
    };

    let _ = service.set_description(SERVICE_DESCRIPTION);
    let _ = service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![
            ServiceAction {
                action_type: ServiceActionType::Restart,
                delay: Duration::from_secs(5),
            },
            ServiceAction {
                action_type: ServiceActionType::Restart,
                delay: Duration::from_secs(15),
            },
            ServiceAction {
                action_type: ServiceActionType::Restart,
                delay: Duration::from_secs(60),
            },
        ]),
    });

    service
        .start(&[] as &[&str])
        .map_err(|e| format!("Khởi động Windows Service: {e}"))?;

    // 4. Register auto-start for all users
    autostart::set_all_users(true, INSTALL_EXE)?;
    let _ = autostart::delete_run_value(HKEY_CURRENT_USER);

    // 5. Register Add/Remove Programs (Settings -> Apps -> Installed apps)
    register_uninstall_entry()?;

    // 6. Create Start Menu shortcut
    let _ = create_start_menu_shortcut(INSTALL_EXE, START_MENU_LNK);

    // 7. Launch UI agent under the non-elevated desktop user via explorer.exe
    let _ = Command::new("explorer.exe").arg(INSTALL_EXE).spawn();

    Ok(())
}

pub fn run_uninstall() {
    if !is_elevated() {
        if let Err(e) = relaunch_elevated("--uninstall") {
            show_message_box(APP_NAME, &e, true);
        }
        return;
    }

    if !ask_yes_no(
        "Gỡ cài đặt SearchFile",
        "Bạn có chắc chắn muốn gỡ cài đặt SearchFile và dừng Windows Service tìm kiếm không?",
    ) {
        return;
    }

    let remove_data = ask_yes_no(
        "Xóa dữ liệu chỉ mục?",
        "Bạn có muốn xóa luôn dữ liệu chỉ mục (C:\\ProgramData\\SearchFile) không?",
    );

    match uninstall_inner(remove_data) {
        Ok(self_delete) => {
            show_message_box(
                "Đã gỡ cài đặt SearchFile",
                "SearchFile đã được gỡ bỏ hoàn toàn khỏi hệ thống.",
                false,
            );
            if self_delete {
                let _ = Command::new("cmd.exe")
                    .args([
                        "/c",
                        &format!(
                            "ping 127.0.0.1 -n 3 > nul & rmdir /s /q \"{INSTALL_DIR}\""
                        ),
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
        Err(e) => {
            show_message_box(
                "Lỗi gỡ cài đặt",
                &format!("Có lỗi xảy ra khi gỡ cài đặt:\n{e}"),
                true,
            );
        }
    }
}

fn uninstall_inner(remove_data: bool) -> Result<bool, String> {
    broadcast_quit();
    stop_and_delete_service()?;
    std::thread::sleep(Duration::from_millis(600));

    let _ = autostart::delete_run_value(HKEY_LOCAL_MACHINE);
    let _ = autostart::delete_run_value(HKEY_CURRENT_USER);
    unregister_uninstall_entry();
    let _ = std::fs::remove_file(START_MENU_LNK);

    if remove_data {
        let _ = std::fs::remove_dir_all(service_data_dir());
    }

    let self_delete = is_running_from_install_dir();
    if !self_delete && Path::new(INSTALL_DIR).exists() {
        let _ = std::fs::remove_dir_all(INSTALL_DIR);
    }
    Ok(self_delete)
}

fn stop_service_if_running() {
    let Ok(manager) =
        ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    else {
        return;
    };
    let Ok(service) = manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::QUERY_STATUS,
    ) else {
        return;
    };
    if let Ok(status) = service.query_status() {
        if status.current_state != ServiceState::Stopped {
            let _ = service.stop();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                if let Ok(st) = service.query_status() {
                    if st.current_state == ServiceState::Stopped {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

fn stop_and_delete_service() -> Result<(), String> {
    stop_service_if_running();
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("Mở ServiceManager: {e}"))?;
    if let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::DELETE) {
        service
            .delete()
            .map_err(|e| format!("Xóa Windows Service: {e}"))?;
    }
    Ok(())
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..10 {
        match std::fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                if attempt == 3 {
                    // Fallback: force-close any lingering SearchFile.exe still holding the file lock
                    let my_pid = std::process::id();
                    let _ = Command::new("taskkill.exe")
                        .args(["/F", "/FI", &format!("PID ne {my_pid}"), "/IM", "SearchFile.exe"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output();
                }
                std::thread::sleep(Duration::from_millis(350));
            }
        }
    }
    Err(format!(
        "Không thể copy file sang {}: {last_err}",
        dst.display()
    ))
}

fn register_uninstall_entry() -> Result<(), String> {
    let subkey = to_wide(UNINSTALL_REG_KEY);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            None,
            None,
            Default::default(),
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("Không tạo được khóa Uninstall: {status:?}"));
    }

    let size_kb = std::fs::metadata(INSTALL_EXE)
        .map(|m| (m.len() / 1024) as u32)
        .unwrap_or(15_000);
    let uninstall_cmd = format!("\"{INSTALL_EXE}\" --uninstall");

    set_reg_sz(hkey, "DisplayName", APP_NAME);
    set_reg_sz(hkey, "DisplayVersion", APP_VERSION);
    set_reg_sz(hkey, "Publisher", "SearchFile");
    set_reg_sz(hkey, "InstallLocation", INSTALL_DIR);
    set_reg_sz(hkey, "DisplayIcon", INSTALL_EXE);
    set_reg_sz(hkey, "UninstallString", &uninstall_cmd);
    set_reg_sz(hkey, "QuietUninstallString", &uninstall_cmd);
    set_reg_dword(hkey, "EstimatedSize", size_kb);
    set_reg_dword(hkey, "NoModify", 1);
    set_reg_dword(hkey, "NoRepair", 1);

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    Ok(())
}

fn unregister_uninstall_entry() {
    let subkey = to_wide(UNINSTALL_REG_KEY);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(subkey.as_ptr()));
    }
}

fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
    let n = to_wide(name);
    let v = to_wide(value);
    let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
    unsafe {
        let _ = RegSetValueExW(hkey, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes));
    }
}

fn set_reg_dword(hkey: HKEY, name: &str, value: u32) {
    let n = to_wide(name);
    let bytes = value.to_le_bytes();
    unsafe {
        let _ = RegSetValueExW(hkey, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&bytes));
    }
}

fn create_start_menu_shortcut(target_exe: &str, shortcut_path: &str) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
            let target_w = to_wide(target_exe);
            let desc_w = to_wide("Tìm kiếm nhanh kiểu macOS Spotlight (Ctrl + Space)");
            let dir_w = to_wide(INSTALL_DIR);
            link.SetPath(PCWSTR(target_w.as_ptr()))
                .map_err(|e| e.to_string())?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))
                .map_err(|e| e.to_string())?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
                .map_err(|e| e.to_string())?;
            let persist: IPersistFile = link.cast().map_err(|e| e.to_string())?;
            let lnk_w = to_wide(shortcut_path);
            persist
                .Save(PCWSTR(lnk_w.as_ptr()), true)
                .map_err(|e| e.to_string())?;
            Ok(())
        })();
        CoUninitialize();
        res
    }
}
