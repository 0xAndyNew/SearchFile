use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::core::{PCWSTR, w};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::UI::Shell::{
    SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHEmptyRecycleBinW, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::platform::to_wide;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn open_target(target: &str) -> Result<(), String> {
    let target_w = to_wide(target);
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target_w.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(format!("Không thể mở '{target}' (mã lỗi {})", res.0 as isize));
    }
    Ok(())
}

pub fn launch_uwp_app(app_id: &str) -> Result<(), String> {
    let arg = format!("shell:AppsFolder\\{app_id}");
    Command::new("explorer.exe")
        .arg(arg)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở ứng dụng '{app_id}': {e}"))
}

pub fn reveal_in_explorer(path: &str) -> Result<(), String> {
    let arg = format!("/select,\"{path}\"");
    Command::new("explorer.exe")
        .raw_arg(arg)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở Explorer: {e}"))
}

pub fn show_properties(path: &str) -> Result<(), String> {
    let path_w = to_wide(path);
    let verb_w = to_wide("properties");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(path_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|e| format!("Không thể mở Properties: {e}"))
}

pub fn run_system_action(action_id: &str) -> Result<(), String> {
    match action_id {
        "sys:lock" => unsafe { LockWorkStation() }.map_err(|e| format!("Lỗi khóa máy: {e}")),
        "sys:sleep" => {
            let ok = unsafe { SetSuspendState(0, 0, 0) };
            if ok != 0 {
                Ok(())
            } else {
                Err("Không thể chuyển sang chế độ ngủ".into())
            }
        }
        "sys:shutdown" => Command::new("shutdown.exe")
            .args(["/s", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Lỗi tắt máy: {e}")),
        "sys:restart" => Command::new("shutdown.exe")
            .args(["/r", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Lỗi khởi động lại: {e}")),
        "sys:empty_recycle_bin" => unsafe {
            SHEmptyRecycleBinW(None, None, SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI)
        }
        .map_err(|e| format!("Lỗi dọn thùng rác: {e}")),
        "sys:recycle_bin" => open_target("shell:RecycleBinFolder"),
        "sys:taskmgr" => open_target("taskmgr.exe"),
        "sys:control" => open_target("control.exe"),
        "sys:devmgmt" => open_target("devmgmt.msc"),
        "sys:services" => open_target("services.msc"),
        "sys:cmd" => open_target("cmd.exe"),
        "sys:powershell" => open_target("powershell.exe"),
        "sys:explorer" => open_target("explorer.exe"),
        "sys:env" => open_target("SystemPropertiesAdvanced.exe"),
        "sys:snip" => open_target("ms-screenclip:"),
        other if other.starts_with("ms-settings:") => open_target(other),
        other => open_target(other),
    }
}
