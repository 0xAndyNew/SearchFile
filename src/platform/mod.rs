pub mod autostart;
pub mod icons;
pub mod installer;
pub mod shell;
pub mod win_daemon;
pub mod win_window;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, PostMessageW, RegisterWindowMessageW,
};

pub const DAEMON_CLASS_NAME: &str = "SearchFileDaemonWndClass";
pub const WAKE_MSG_NAME: &str = "SearchFile_Wake_Msg_v1";
pub const QUIT_MSG_NAME: &str = "SearchFile_Quit_Msg_v1";
const SINGLE_INSTANCE_MUTEX: &str = r"Local\SearchFile_SingleInstance_Mutex_v1";

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wake_message_id() -> u32 {
    let w = to_wide(WAKE_MSG_NAME);
    unsafe { RegisterWindowMessageW(PCWSTR(w.as_ptr())) }
}

pub fn quit_message_id() -> u32 {
    let w = to_wide(QUIT_MSG_NAME);
    unsafe { RegisterWindowMessageW(PCWSTR(w.as_ptr())) }
}

pub fn broadcast_wake() {
    let msg = wake_message_id();
    if msg != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND_BROADCAST), msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn broadcast_quit() {
    let msg = quit_message_id();
    if msg != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND_BROADCAST), msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub struct InstanceGuard {
    _handle: HANDLE,
}

/// Returns `Some(guard)` if this is the first UI instance in the current user session,
/// or `None` if another instance is already running.
pub fn acquire_single_instance() -> Option<InstanceGuard> {
    use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
    let w = to_wide(SINGLE_INSTANCE_MUTEX);
    let handle = unsafe { CreateMutexW(None, true, PCWSTR(w.as_ptr())) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        return None;
    }
    Some(InstanceGuard { _handle: handle })
}

/// Enumerate fixed drives (e.g. `C:\`, `D:\`) and removable drives (`E:\`).
pub fn list_local_drives() -> Vec<std::path::PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDriveStringsW};
    // DRIVE_REMOVABLE = 2, DRIVE_FIXED = 3
    let mut buf = vec![0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    let mut drives = Vec::new();
    if len == 0 {
        return drives;
    }
    for slice in buf[..len.min(buf.len())].split(|&c| c == 0) {
        if slice.is_empty() {
            continue;
        }
        let mut null_term = slice.to_vec();
        null_term.push(0);
        let dtype = unsafe { GetDriveTypeW(PCWSTR(null_term.as_ptr())) };
        if dtype == 2 || dtype == 3 {
            let s = String::from_utf16_lossy(slice);
            drives.push(std::path::PathBuf::from(s));
        }
    }
    drives
}

/// Read Windows 10/11 AppsUseLightTheme registry value (returns `true` if dark mode is active).
pub fn is_system_dark_mode() -> bool {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_VALUE_TYPE, RegGetValueW, RRF_RT_REG_DWORD,
    };
    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide("AppsUseLightTheme");
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let mut vtype = REG_VALUE_TYPE::default();
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            Some(&mut vtype),
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        data == 0
    } else {
        true
    }
}
