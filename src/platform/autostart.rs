use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW, RRF_RT_REG_SZ,
};

use crate::model::APP_NAME;
use crate::platform::to_wide;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutostartState {
    Disabled,
    EnabledCurrentUser,
    EnabledAllUsers,
}

impl AutostartState {
    pub fn is_enabled(self) -> bool {
        !matches!(self, AutostartState::Disabled)
    }
}

pub fn get_state() -> AutostartState {
    if read_run_value(HKEY_LOCAL_MACHINE).is_some() {
        AutostartState::EnabledAllUsers
    } else if read_run_value(HKEY_CURRENT_USER).is_some() {
        AutostartState::EnabledCurrentUser
    } else {
        AutostartState::Disabled
    }
}

pub fn set_current_user(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" --minimized", exe.display());
        write_run_value(HKEY_CURRENT_USER, &cmd)
    } else {
        delete_run_value(HKEY_CURRENT_USER)
    }
}

pub fn set_all_users(enabled: bool, exe_path: &str) -> Result<(), String> {
    if enabled {
        let cmd = format!("\"{exe_path}\" --minimized");
        write_run_value(HKEY_LOCAL_MACHINE, &cmd)
    } else {
        delete_run_value(HKEY_LOCAL_MACHINE)
    }
}

fn read_run_value(root: HKEY) -> Option<String> {
    let subkey = to_wide(RUN_SUBKEY);
    let name = to_wide(APP_NAME);
    let mut size: u32 = 0;
    let mut vtype = REG_VALUE_TYPE::default();
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            Some(&mut vtype),
            None,
            Some(&mut size),
        )
    };
    if status.is_err() || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize) / 2];
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            Some(&mut vtype),
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn write_run_value(root: HKEY, value: &str) -> Result<(), String> {
    let subkey = to_wide(RUN_SUBKEY);
    let name = to_wide(APP_NAME);
    let val_w = to_wide(value);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            root,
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
        return Err(format!("Không mở được Registry Run: {status:?}"));
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2)
    };
    let set_status = unsafe { RegSetValueExW(hkey, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set_status.is_err() {
        return Err(format!("Không ghi được Registry Run: {set_status:?}"));
    }
    Ok(())
}

pub fn delete_run_value(root: HKEY) -> Result<(), String> {
    let subkey = to_wide(RUN_SUBKEY);
    let name = to_wide(APP_NAME);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            root,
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
        return Ok(());
    }
    let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(name.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    Ok(())
}
