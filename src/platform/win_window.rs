use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetActiveWindow, SetFocus, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, GWL_EXSTYLE, GetCursorPos,
    GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST,
    LWA_ALPHA, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongW, SetWindowPos, ShowWindow,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
};

pub fn apply_spotlight_window_style(hwnd: HWND, dark_mode: bool) {
    unsafe {
        // Hide from Taskbar & Alt+Tab, enable WS_EX_LAYERED for smooth DWM alpha fade-in
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let new_style = (ex_style | (WS_EX_TOOLWINDOW.0 as i32) | (WS_EX_LAYERED.0 as i32))
            & !(WS_EX_APPWINDOW.0 as i32);
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_style);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);

        // Disable DWM default abrupt show/hide transition so our custom fade-in is silky smooth
        let disable_trans: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable_trans as *const _ as *const _,
            std::mem::size_of_val(&disable_trans) as u32,
        );

        // Windows 11 rounded corners
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    set_dark_frame(hwnd, dark_mode);
}

pub fn set_dark_frame(hwnd: HWND, dark_mode: bool) {
    let val: i32 = if dark_mode { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const _ as *const _,
            std::mem::size_of_val(&val) as u32,
        );
    }
}

/// Center the Spotlight window horizontally on the monitor under the mouse cursor,
/// ~20% down from the top, and reliably bring it to foreground focus.
pub fn show_and_focus_on_cursor_monitor(hwnd: HWND, width_px: i32, height_px: i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let work = info.rcWork;
            let mon_w = work.right - work.left;
            let mon_h = work.bottom - work.top;
            let x = work.left + (mon_w - width_px) / 2;
            let y = work.top + ((mon_h as f32) * 0.18) as i32;
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width_px,
                height_px,
                Default::default(),
            );
        }

        // Start transparent so our 95ms cubic ease-out fade-in never flashes
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOW);
        force_focus(hwnd);
    }
}

pub fn set_window_alpha(hwnd: HWND, alpha: u8) {
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

pub fn is_foreground(hwnd: HWND) -> bool {
    unsafe { GetForegroundWindow() == hwnd }
}

/// Returns `true` if a mouse button is currently pressed while the cursor is outside `hwnd`.
pub fn is_mouse_clicked_outside(hwnd: HWND) -> bool {
    unsafe {
        let down = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_MBUTTON.0 as i32) as u16 & 0x8000) != 0;
        if !down {
            return false;
        }
        let mut pt = POINT::default();
        let mut rect = RECT::default();
        if !GetCursorPos(&mut pt).is_ok() || !GetWindowRect(hwnd, &mut rect).is_ok() {
            return false;
        }
        pt.x < rect.left || pt.x > rect.right || pt.y < rect.top || pt.y > rect.bottom
    }
}

pub fn force_focus(hwnd: HWND) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let fg = GetForegroundWindow();
        let fg_thread = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let cur_thread = GetCurrentThreadId();
        let attached = if fg_thread != 0 && fg_thread != cur_thread {
            AttachThreadInput(fg_thread, cur_thread, true).as_bool()
        } else {
            false
        };

        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(Some(hwnd));

        if attached {
            let _ = AttachThreadInput(fg_thread, cur_thread, false);
        }
    }
}

pub fn resize_window(hwnd: HWND, width_px: i32, height_px: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            width_px,
            height_px,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

pub fn extract_hwnd_from_frame(frame: &eframe::Frame) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = frame.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}
