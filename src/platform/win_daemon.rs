use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use std::cell::RefCell;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicIsize, Ordering},
};
use tracing::{info, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, MSGFLT_ALLOW, PostMessageW,
    PostQuitMessage, RegisterClassW, TranslateMessage, WM_APP, WM_CLIPBOARDUPDATE, WM_HOTKEY,
    WNDCLASSW, WS_POPUP,
};

use crate::hotkey::HotkeySpec;
use crate::model::{APP_NAME, AppEvent, DaemonCmd};
use crate::platform::{DAEMON_CLASS_NAME, quit_message_id, to_wide, wake_message_id};

const HOTKEY_ID: i32 = 1;
const WM_APP_CMD: u32 = WM_APP + 10;

struct DaemonContext {
    event_tx: Sender<AppEvent>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    cmd_rx: Receiver<DaemonCmd>,
    current_hotkey: Option<HotkeySpec>,
    wake_msg: u32,
    quit_msg: u32,
    last_clip_text: String,
    menu_open: MenuItem,
    menu_status: MenuItem,
    menu_autostart: CheckMenuItem,
    _tray: Option<TrayIcon>,
}

thread_local! {
    static DAEMON_STATE: RefCell<Option<DaemonContext>> = const { RefCell::new(None) };
}
static DAEMON_HWND: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone)]
pub struct DaemonHandle {
    cmd_tx: Sender<DaemonCmd>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl DaemonHandle {
    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        *self.egui_ctx.lock().unwrap() = Some(ctx);
    }

    pub fn send(&self, cmd: DaemonCmd) {
        let _ = self.cmd_tx.send(cmd);
        let raw = DAEMON_HWND.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_APP_CMD, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn spawn_daemon(
    initial_hotkey: String,
    initial_autostart: bool,
    event_tx: Sender<AppEvent>,
) -> DaemonHandle {
    let (cmd_tx, cmd_rx) = unbounded();
    let egui_ctx = Arc::new(Mutex::new(None));
    let egui_ctx_clone = egui_ctx.clone();

    std::thread::Builder::new()
        .name("win-daemon".into())
        .spawn(move || {
            run_daemon_thread(
                initial_hotkey,
                initial_autostart,
                event_tx,
                egui_ctx_clone,
                cmd_rx,
            );
        })
        .expect("Failed to spawn win-daemon thread");

    DaemonHandle { cmd_tx, egui_ctx }
}

fn emit(state: &DaemonContext, ev: AppEvent) {
    let _ = state.event_tx.send(ev);
    if let Some(ctx) = state.egui_ctx.lock().unwrap().as_ref() {
        ctx.request_repaint();
    }
}

fn run_daemon_thread(
    initial_hotkey: String,
    initial_autostart: bool,
    event_tx: Sender<AppEvent>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    cmd_rx: Receiver<DaemonCmd>,
) {
    let class_w = to_wide(DAEMON_CLASS_NAME);
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(Into::into)
        .unwrap_or_default();

    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_w.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    // Invisible top-level WS_POPUP window receives WM_HOTKEY, WM_CLIPBOARDUPDATE, AND HWND_BROADCAST
    let hwnd = match unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_w.as_ptr()),
            PCWSTR(class_w.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            warn!("CreateWindowExW for daemon failed: {e}");
            return;
        }
    };

    DAEMON_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

    let wake_msg = wake_message_id();
    let quit_msg = quit_message_id();
    unsafe {
        // Allow elevated installer to send QUIT/WAKE messages across UIPI
        if wake_msg != 0 {
            let _ = ChangeWindowMessageFilterEx(hwnd, wake_msg, MSGFLT_ALLOW, None);
        }
        if quit_msg != 0 {
            let _ = ChangeWindowMessageFilterEx(hwnd, quit_msg, MSGFLT_ALLOW, None);
        }
        let _ = AddClipboardFormatListener(hwnd);
    }

    // Build tray menu
    let menu = Menu::new();
    let menu_open = MenuItem::new(format!("Mở {APP_NAME} ({initial_hotkey})"), true, None);
    let menu_status = MenuItem::new("Trạng thái: Đang khởi động...", false, None);
    let menu_reindex = MenuItem::new("Quét lại chỉ mục", true, None);
    let menu_settings = MenuItem::new("Cài đặt...", true, None);
    let menu_autostart = CheckMenuItem::new("Khởi động cùng Windows", true, initial_autostart, None);
    let menu_quit = MenuItem::new("Thoát", true, None);

    let _ = menu.append(&menu_open);
    let _ = menu.append(&menu_status);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&menu_reindex);
    let _ = menu.append(&menu_settings);
    let _ = menu.append(&menu_autostart);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&menu_quit);

    let id_open = menu_open.id().clone();
    let id_reindex = menu_reindex.id().clone();
    let id_settings = menu_settings.id().clone();
    let id_autostart = menu_autostart.id().clone();
    let id_quit = menu_quit.id().clone();

    let tx_menu = event_tx.clone();
    let ctx_menu = egui_ctx.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let ev = if event.id == id_open {
            Some(AppEvent::ShowWindow)
        } else if event.id == id_reindex {
            Some(AppEvent::TriggerReindex)
        } else if event.id == id_settings {
            Some(AppEvent::OpenSettings)
        } else if event.id == id_autostart {
            Some(AppEvent::ToggleAutostart)
        } else if event.id == id_quit {
            Some(AppEvent::Quit)
        } else {
            None
        };
        if let Some(ev) = ev {
            if matches!(ev, AppEvent::ShowWindow | AppEvent::OpenSettings | AppEvent::ToggleWindow) {
                unsafe {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                }
            }
            let _ = tx_menu.send(ev);
            if let Some(ctx) = ctx_menu.lock().unwrap().as_ref() {
                ctx.request_repaint();
            }
        }
    })));

    let tx_tray = event_tx.clone();
    let ctx_tray = egui_ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
            let _ = tx_tray.send(AppEvent::ToggleWindow);
            if let Some(ctx) = ctx_tray.lock().unwrap().as_ref() {
                ctx.request_repaint();
            }
        }
    }));

    let tray = match create_tray_icon() {
        Ok(icon) => TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(format!("{APP_NAME} ({initial_hotkey})"))
            .with_icon(icon)
            .build()
            .ok(),
        Err(e) => {
            warn!("Failed to build tray icon: {e}");
            None
        }
    };

    let mut ctx = DaemonContext {
        event_tx,
        egui_ctx,
        cmd_rx,
        current_hotkey: None,
        wake_msg,
        quit_msg,
        last_clip_text: String::new(),
        menu_open,
        menu_status,
        menu_autostart,
        _tray: tray,
    };

    // Register initial hotkey
    apply_hotkey(hwnd, &mut ctx, &initial_hotkey, false);

    DAEMON_STATE.with(|cell| {
        *cell.borrow_mut() = Some(ctx);
    });

    info!("win-daemon message loop started");
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        let _ = RemoveClipboardFormatListener(hwnd);
        let _ = DestroyWindow(hwnd);
    }

    DAEMON_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    DAEMON_HWND.store(0, Ordering::SeqCst);
}

fn apply_hotkey(hwnd: HWND, ctx: &mut DaemonContext, hotkey_str: &str, notify_ui: bool) {
    let parsed = match HotkeySpec::parse(hotkey_str) {
        Ok(s) => s,
        Err(e) => {
            if notify_ui {
                emit(
                    ctx,
                    AppEvent::HotkeyUpdateResult {
                        hotkey: hotkey_str.to_string(),
                        result: Err(e),
                    },
                );
            }
            return;
        }
    };

    let prev = ctx.current_hotkey;
    if prev.is_some() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        }
    }

    let ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, parsed.win32_modifiers(), parsed.vk) };
    match ok {
        Ok(()) => {
            ctx.current_hotkey = Some(parsed);
            ctx.menu_open.set_text(format!("Mở {APP_NAME} ({parsed})"));
            info!("Registered global hotkey: {parsed}");
            if notify_ui {
                emit(
                    ctx,
                    AppEvent::HotkeyUpdateResult {
                        hotkey: parsed.to_string(),
                        result: Ok(()),
                    },
                );
            }
        }
        Err(e) => {
            // Rollback previous hotkey
            if let Some(old) = prev {
                let _ = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, old.win32_modifiers(), old.vk) };
            }
            let msg = format!(
                "Không thể đăng ký '{parsed}' — có thể ứng dụng khác đang sử dụng phím tắt này ({e})"
            );
            warn!("{msg}");
            emit(
                ctx,
                AppEvent::HotkeyUpdateResult {
                    hotkey: hotkey_str.to_string(),
                    result: Err(msg),
                },
            );
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = DAEMON_STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(ctx) = guard.as_mut() else {
            return false;
        };
        if msg == WM_HOTKEY && (wparam.0 as i32) == HOTKEY_ID {
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
            emit(ctx, AppEvent::ToggleWindow);
            return true;
        }
        if msg == WM_CLIPBOARDUPDATE {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                if let Ok(text) = cb.get_text() {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && text != ctx.last_clip_text {
                        ctx.last_clip_text = text.clone();
                        emit(ctx, AppEvent::ClipboardChanged(text));
                    }
                }
            }
            return true;
        }
        if msg == WM_APP_CMD {
            let mut cmds = Vec::new();
            while let Ok(c) = ctx.cmd_rx.try_recv() {
                cmds.push(c);
            }
            for cmd in cmds {
                match cmd {
                    DaemonCmd::UpdateHotkey(hk) => apply_hotkey(hwnd, ctx, &hk, true),
                    DaemonCmd::UpdateTrayStatus {
                        hotkey,
                        backend_label,
                        autostart,
                    } => {
                        ctx.menu_open.set_text(format!("Mở {APP_NAME} ({hotkey})"));
                        ctx.menu_status.set_text(format!("Chế độ: {backend_label}"));
                        ctx.menu_autostart.set_checked(autostart);
                    }
                    DaemonCmd::Quit => {
                        unsafe { PostQuitMessage(0) };
                    }
                }
            }
            return true;
        }
        if ctx.wake_msg != 0 && msg == ctx.wake_msg {
            emit(ctx, AppEvent::ShowWindow);
            return true;
        }
        if ctx.quit_msg != 0 && msg == ctx.quit_msg {
            emit(ctx, AppEvent::Quit);
            return true;
        }
        false
    });
    if handled {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Generate a crisp 32x32 RGBA magnifying glass icon in memory (no external .ico/.png file needed).
pub fn generate_icon_rgba() -> Vec<u8> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let idx = (y * size + x) * 4;

            // Rounded blue badge background
            let dx = (fx - 16.0).abs() - 10.0;
            let dy = (fy - 16.0).abs() - 10.0;
            let bg_dist = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - 5.0;
            if bg_dist <= 0.5 {
                let alpha = ((0.5 - bg_dist).clamp(0.0, 1.0) * 255.0) as u8;
                // Smooth indigo-to-blue gradient
                let t = (fx + fy) / 64.0;
                rgba[idx] = (37.0 + t * 22.0) as u8;
                rgba[idx + 1] = (99.0 + t * 31.0) as u8;
                rgba[idx + 2] = (235.0 + t * 11.0) as u8;
                rgba[idx + 3] = alpha;

                // Magnifying glass ring centered at (14, 14), radius 5.8
                let r = (fx - 14.0).hypot(fy - 14.0);
                let ring = (r - 5.8).abs();

                // Handle from (18.2, 18.2) to (24.0, 24.0)
                let hx = fx - 18.2;
                let hy = fy - 18.2;
                let proj = ((hx + hy) * 0.5).clamp(0.0, 5.8);
                let handle = (hx - proj).hypot(hy - proj);

                let glyph = ring.min(handle);
                if glyph <= 1.75 {
                    let cov = ((1.75 - glyph) / 0.8).clamp(0.0, 1.0);
                    rgba[idx] = (rgba[idx] as f32 * (1.0 - cov) + 255.0 * cov) as u8;
                    rgba[idx + 1] = (rgba[idx + 1] as f32 * (1.0 - cov) + 255.0 * cov) as u8;
                    rgba[idx + 2] = (rgba[idx + 2] as f32 * (1.0 - cov) + 255.0 * cov) as u8;
                }
            }
        }
    }
    rgba
}

fn create_tray_icon() -> Result<Icon, String> {
    let rgba = generate_icon_rgba();
    Icon::from_rgba(rgba, 32, 32).map_err(|e| e.to_string())
}
