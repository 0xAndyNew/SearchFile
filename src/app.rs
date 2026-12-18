use crossbeam_channel::Receiver;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Key, Layout, Margin, RichText, Sense, Stroke, Vec2,
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;

use crate::config::{AppConfig, IndexConfig, SearchEngineKind, ThemeMode};
use crate::hotkey::HotkeySpec;
use crate::model::{
    APP_NAME, APP_VERSION, AppEvent, BackendMode, DaemonCmd, IndexStats, ItemKind, SearchFilter,
    SearchResult, format_bytes,
};
use crate::platform::autostart::{self, AutostartState};
use crate::platform::icons::IconCache;
use crate::platform::installer::{self, INSTALL_EXE};
use crate::platform::shell;
use crate::platform::win_daemon::DaemonHandle;
use crate::platform::win_window;
use crate::search::engine::SearchEngine;
use crate::search::normalize::parse_query;
use crate::theme::{Palette, apply_theme, badge_color, install_vietnamese_fonts, resolve_dark};

pub const SPOTLIGHT_WIDTH: f32 = 660.0;
pub const SEARCH_BAR_HEIGHT: f32 = 56.0;
const ROW_HEIGHT: f32 = 54.0;
const MAX_VISIBLE_ROWS: usize = 8;
const LIST_PAD_V: f32 = 6.0;
const EMPTY_RESULTS_HEIGHT: f32 = 48.0;
const TOAST_HEIGHT: f32 = 28.0;
const HEIGHT_SETTINGS: f32 = 520.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Files,
    Content,
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordingTarget {
    None,
    OpenHotkey,
    SettingsHotkey,
}

struct Toast {
    message: String,
    is_error: bool,
    expires_at: Instant,
}

pub struct SpotlightApp {
    config: AppConfig,
    index_cfg: IndexConfig,
    index_roots_text: String,
    excluded_dirs_text: String,
    content_roots_text: String,
    content_excluded_text: String,
    content_exts_text: String,

    engine: SearchEngine,
    daemon: DaemonHandle,
    event_rx: Receiver<AppEvent>,
    icons: IconCache,

    hwnd: Option<HWND>,
    dark_mode: bool,
    palette: Palette,
    visible: bool,
    start_minimized: bool,
    shown_at: Instant,
    seen_focus: bool,
    focus_retries: u8,
    focus_input: bool,
    select_all_input: bool,

    query: String,
    last_sent_query: String,
    last_sent_filter: SearchFilter,
    query_dirty_since: Option<Instant>,
    tab_filter: SearchFilter,
    active_gen: u64,
    results: Vec<SearchResult>,
    selected_idx: usize,
    scroll_to_selected: bool,
    pending_confirm_id: Option<String>,
    stats: IndexStats,
    last_stats_poll: Instant,

    current_height: f32,
    last_applied_height: f32,
    current_alpha: u8,

    show_settings: bool,
    settings_tab: SettingsTab,
    recording: RecordingTarget,
    autostart_state: AutostartState,
    toast: Option<Toast>,
}

impl SpotlightApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        engine: SearchEngine,
        daemon: DaemonHandle,
        event_rx: Receiver<AppEvent>,
        start_minimized: bool,
    ) -> Self {
        install_vietnamese_fonts(&cc.egui_ctx);
        let dark_mode = resolve_dark(config.theme);
        let palette = apply_theme(&cc.egui_ctx, dark_mode);
        daemon.set_egui_ctx(cc.egui_ctx.clone());
        engine.set_egui_ctx(cc.egui_ctx.clone());

        let autostart_state = autostart::get_state();
        let icons = IconCache::new(cc.egui_ctx.clone());
        let index_cfg = config.local_index.clone();
        let app = Self {
            config,
            index_roots_text: index_cfg.index_roots.join("\n"),
            excluded_dirs_text: index_cfg.excluded_dirs.join("\n"),
            content_roots_text: index_cfg.content_roots.join("\n"),
            content_excluded_text: index_cfg.content_excluded_dirs.join("\n"),
            content_exts_text: index_cfg.content_extensions.join(", "),
            index_cfg,
            engine,
            daemon,
            event_rx,
            icons,
            hwnd: None,
            dark_mode,
            palette,
            visible: !start_minimized,
            start_minimized,
            shown_at: Instant::now(),
            seen_focus: false,
            focus_retries: if start_minimized { 0 } else { 8 },
            focus_input: !start_minimized,
            select_all_input: false,
            query: String::new(),
            last_sent_query: String::new(),
            last_sent_filter: SearchFilter::All,
            query_dirty_since: None,
            tab_filter: SearchFilter::All,
            active_gen: 0,
            results: Vec::new(),
            selected_idx: 0,
            scroll_to_selected: false,
            pending_confirm_id: None,
            stats: IndexStats::default(),
            last_stats_poll: Instant::now(),
            current_height: SEARCH_BAR_HEIGHT,
            last_applied_height: SEARCH_BAR_HEIGHT,
            current_alpha: 0,
            show_settings: false,
            settings_tab: SettingsTab::General,
            recording: RecordingTarget::None,
            autostart_state,
            toast: None,
        };
        app.sync_tray();
        app
    }

    fn sync_index_cfg_buffers(&mut self) {
        self.index_roots_text = self.index_cfg.index_roots.join("\n");
        self.excluded_dirs_text = self.index_cfg.excluded_dirs.join("\n");
        self.content_roots_text = self.index_cfg.content_roots.join("\n");
        self.content_excluded_text = self.index_cfg.content_excluded_dirs.join("\n");
        self.content_exts_text = self.index_cfg.content_extensions.join(", ");
    }

    fn sync_tray(&self) {
        self.daemon.send(DaemonCmd::UpdateTrayStatus {
            hotkey: self.config.hotkey.clone(),
            backend_label: self.stats.backend_mode.label().to_string(),
            autostart: self.autostart_state.is_enabled(),
        });
    }

    fn has_active_toast(&self) -> bool {
        self.toast
            .as_ref()
            .is_some_and(|t| Instant::now() < t.expires_at)
    }

    fn shows_dropdown(&self) -> bool {
        !self.show_settings
            && (!self.results.is_empty()
                || !self.query.trim().is_empty()
                || self.tab_filter != SearchFilter::All)
    }

    fn desired_height(&self) -> f32 {
        let toast_h = if self.has_active_toast() { TOAST_HEIGHT } else { 0.0 };
        if self.show_settings {
            HEIGHT_SETTINGS + toast_h
        } else if self.shows_dropdown() {
            let list_h = if self.results.is_empty() {
                EMPTY_RESULTS_HEIGHT
            } else {
                let rows = self.results.len().min(MAX_VISIBLE_ROWS) as f32;
                rows * ROW_HEIGHT + LIST_PAD_V * 2.0
            };
            SEARCH_BAR_HEIGHT + 1.0 + list_h + toast_h
        } else {
            SEARCH_BAR_HEIGHT + toast_h
        }
    }

    fn reset_search_state(&mut self) {
        self.query.clear();
        self.last_sent_query.clear();
        self.last_sent_filter = SearchFilter::All;
        self.query_dirty_since = None;
        self.tab_filter = SearchFilter::All;
        self.results.clear();
        self.selected_idx = 0;
        self.pending_confirm_id = None;
        // Bump generation so any late response from the previous session is ignored
        self.active_gen = self.active_gen.wrapping_add(1000);
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.reset_search_state();
        self.visible = true;
        self.shown_at = Instant::now();
        self.seen_focus = false;
        self.focus_retries = 8;
        self.focus_input = !self.show_settings;
        self.select_all_input = false;
        self.current_alpha = 0;
        self.engine.poll_stats();
        let h = self.desired_height();
        self.current_height = h;
        let ppp = ctx.pixels_per_point();
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(SPOTLIGHT_WIDTH, h)));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        if let Some(hwnd) = self.hwnd {
            win_window::show_and_focus_on_cursor_monitor(
                hwnd,
                (SPOTLIGHT_WIDTH * ppp).round() as i32,
                (h * ppp).round() as i32,
            );
            self.last_applied_height = h;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.visible = false;
        self.seen_focus = false;
        self.focus_retries = 0;
        self.show_settings = false;
        self.recording = RecordingTarget::None;
        self.reset_search_state();
        if let Some(hwnd) = self.hwnd {
            win_window::hide_window(hwnd);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn set_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(4),
        });
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                AppEvent::ToggleWindow => {
                    if self.visible {
                        self.hide_window(ctx);
                    } else {
                        self.show_window(ctx);
                    }
                }
                AppEvent::ShowWindow => self.show_window(ctx),
                AppEvent::OpenSettings => {
                    self.show_settings = true;
                    self.engine.load_index_config();
                    self.autostart_state = autostart::get_state();
                    self.show_window(ctx);
                }
                AppEvent::Quit => {
                    self.engine.shutdown();
                    self.daemon.send(DaemonCmd::Quit);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                AppEvent::TriggerReindex => {
                    self.engine.trigger_reindex_files();
                    self.engine.reload_user_providers();
                }
                AppEvent::ToggleAutostart => {
                    self.toggle_autostart();
                }
                AppEvent::HotkeyUpdateResult { hotkey, result } => {
                    self.recording = RecordingTarget::None;
                    match result {
                        Ok(()) => {
                            self.config.hotkey = hotkey.clone();
                            let _ = self.config.save();
                            self.sync_tray();
                            self.set_toast(format!("Đã đổi phím tắt sang {hotkey}"), false);
                        }
                        Err(e) => {
                            self.set_toast(e, true);
                        }
                    }
                }
                AppEvent::ClipboardChanged(text) => {
                    self.engine.clipboard.push(text);
                    if self.visible && self.effective_filter() == SearchFilter::Clipboard {
                        self.dispatch_query();
                    }
                }
                AppEvent::SearchCompleted {
                    generation,
                    results,
                    ..
                } => {
                    if generation == self.active_gen {
                        self.results = results;
                        if self.selected_idx >= self.results.len() {
                            self.selected_idx = 0;
                        }
                    }
                }
                AppEvent::StatsUpdated(stats) => {
                    let mode_changed = self.stats.backend_mode != stats.backend_mode;
                    self.stats = stats;
                    if mode_changed {
                        self.sync_tray();
                    }
                }
                AppEvent::IndexConfigLoaded(cfg) => {
                    self.index_cfg = cfg;
                    self.sync_index_cfg_buffers();
                }
                AppEvent::Toast { message, is_error } => self.set_toast(message, is_error),
            }
        }
    }

    fn toggle_autostart(&mut self) {
        self.autostart_state = autostart::get_state();
        if self.autostart_state == AutostartState::EnabledAllUsers {
            self.set_toast(
                "Tự khởi động toàn máy đang được quản lý bởi bộ cài (gỡ cài đặt để tắt).",
                false,
            );
            self.sync_tray();
            return;
        }
        let next = !self.autostart_state.is_enabled();
        match autostart::set_current_user(next) {
            Ok(()) => {
                self.autostart_state = autostart::get_state();
                self.config.autostart = next;
                let _ = self.config.save();
                self.sync_tray();
                self.set_toast(
                    if next {
                        "Đã bật khởi động cùng Windows"
                    } else {
                        "Đã tắt khởi động cùng Windows"
                    },
                    false,
                );
            }
            Err(e) => self.set_toast(e, true),
        }
    }

    fn effective_filter(&self) -> SearchFilter {
        parse_query(&self.query).filter.unwrap_or(self.tab_filter)
    }

    fn dispatch_query(&mut self) {
        self.last_sent_query = self.query.clone();
        self.last_sent_filter = self.tab_filter;
        self.pending_confirm_id = None;
        let parsed = parse_query(&self.query);
        let eff = parsed.filter.unwrap_or(self.tab_filter);
        if parsed.text.is_empty() && eff == SearchFilter::All && !parsed.force_web {
            self.results.clear();
            self.selected_idx = 0;
            return;
        }
        self.active_gen = self.engine.query(self.query.clone(), self.tab_filter);
    }

    fn activate_result(&mut self, item: &SearchResult, ctx: &egui::Context, reveal: bool) {
        if item.requires_confirm && !reveal {
            if self.pending_confirm_id.as_deref() != Some(item.id.as_str()) {
                self.pending_confirm_id = Some(item.id.clone());
                self.set_toast(
                    format!("Nhấn Enter lần nữa để xác nhận: {}", item.title),
                    false,
                );
                return;
            }
        }
        self.pending_confirm_id = None;
        self.engine.record_usage(&item.id);

        if reveal && matches!(item.kind, ItemKind::File | ItemKind::Folder | ItemKind::ContentMatch | ItemKind::App) && !item.is_uwp {
            match shell::reveal_in_explorer(&item.target) {
                Ok(()) => self.hide_window(ctx),
                Err(e) => self.set_toast(e, true),
            }
            return;
        }

        let res = match item.kind {
            ItemKind::Calculator | ItemKind::Clipboard => {
                match self.engine.clipboard.copy_to_system(&item.target) {
                    Ok(()) => {
                        self.set_toast("Đã sao chép vào Clipboard!", false);
                        return;
                    }
                    Err(e) => Err(e),
                }
            }
            ItemKind::SystemCmd => shell::run_system_action(&item.target),
            ItemKind::App if item.is_uwp => shell::launch_uwp_app(&item.target),
            _ => shell::open_target(&item.target),
        };

        match res {
            Ok(()) => self.hide_window(ctx),
            Err(e) => self.set_toast(e, true),
        }
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if self.recording != RecordingTarget::None {
            let mut captured: Option<HotkeySpec> = None;
            let mut cancel = false;
            ctx.input(|i| {
                if i.key_pressed(Key::Escape) {
                    cancel = true;
                }
                for ev in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = ev
                    {
                        if let Some(spec) = HotkeySpec::from_egui(*modifiers, *key) {
                            captured = Some(spec);
                        }
                    }
                }
            });
            let target = self.recording;
            if cancel {
                self.recording = RecordingTarget::None;
            } else if let Some(spec) = captured {
                self.recording = RecordingTarget::None;
                let s = spec.to_string();
                match target {
                    RecordingTarget::OpenHotkey => {
                        if s.eq_ignore_ascii_case(&self.config.settings_hotkey) {
                            self.set_toast("Phím tắt trùng với phím mở Cài đặt!", true);
                        } else {
                            self.daemon.send(DaemonCmd::UpdateHotkey(s));
                        }
                    }
                    RecordingTarget::SettingsHotkey => {
                        if s.eq_ignore_ascii_case(&self.config.hotkey) {
                            self.set_toast("Phím tắt trùng với phím mở tìm kiếm!", true);
                        } else {
                            self.config.settings_hotkey = s.clone();
                            let _ = self.config.save();
                            self.set_toast(format!("Đã đổi phím mở Cài đặt sang {s}"), false);
                        }
                    }
                    RecordingTarget::None => {}
                }
            }
            return;
        }

        let settings_spec = HotkeySpec::parse(&self.config.settings_hotkey).ok();
        let (toggle_settings, esc, up, down, enter, ctrl_enter, alt_c, alt_enter, tab) =
            ctx.input(|i| {
                let mut hit_settings = false;
                if let Some(want) = settings_spec {
                    for ev in &i.events {
                        if let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = ev
                        {
                            if HotkeySpec::from_egui(*modifiers, *key) == Some(want) {
                                hit_settings = true;
                                break;
                            }
                        }
                    }
                }
                (
                    hit_settings,
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::ArrowUp) || (i.modifiers.ctrl && i.key_pressed(Key::P)),
                    i.key_pressed(Key::ArrowDown) || (i.modifiers.ctrl && i.key_pressed(Key::N)),
                    !i.modifiers.ctrl && !i.modifiers.alt && i.key_pressed(Key::Enter),
                    i.modifiers.ctrl && i.key_pressed(Key::Enter),
                    i.modifiers.alt && i.key_pressed(Key::C),
                    i.modifiers.alt && i.key_pressed(Key::Enter),
                    i.key_pressed(Key::Tab),
                )
            });

        if toggle_settings {
            self.show_settings = !self.show_settings;
            if self.show_settings {
                self.engine.load_index_config();
                self.autostart_state = autostart::get_state();
            } else {
                self.focus_input = true;
            }
            return;
        }

        if esc {
            if self.show_settings {
                self.show_settings = false;
                self.focus_input = true;
            } else if !self.query.is_empty() {
                self.query.clear();
                self.results.clear();
                self.selected_idx = 0;
                self.focus_input = true;
            } else if self.tab_filter != SearchFilter::All {
                self.tab_filter = SearchFilter::All;
                self.results.clear();
                self.focus_input = true;
            } else {
                self.hide_window(ctx);
            }
            return;
        }

        if self.show_settings {
            return;
        }

        if tab {
            self.tab_filter = self.tab_filter.next();
            self.focus_input = true;
            self.dispatch_query();
        }
        if down && !self.results.is_empty() {
            self.selected_idx = (self.selected_idx + 1) % self.results.len();
            self.scroll_to_selected = true;
            self.pending_confirm_id = None;
        }
        if up && !self.results.is_empty() {
            self.selected_idx = if self.selected_idx == 0 {
                self.results.len() - 1
            } else {
                self.selected_idx - 1
            };
            self.scroll_to_selected = true;
            self.pending_confirm_id = None;
        }
        if let Some(item) = self.results.get(self.selected_idx).cloned() {
            if enter {
                self.activate_result(&item, ctx, false);
            } else if ctrl_enter {
                self.activate_result(&item, ctx, true);
            } else if alt_c {
                match self.engine.clipboard.copy_to_system(&item.target) {
                    Ok(()) => self.set_toast("Đã sao chép đường dẫn / nội dung", false),
                    Err(e) => self.set_toast(e, true),
                }
            } else if alt_enter
                && matches!(item.kind, ItemKind::File | ItemKind::Folder | ItemKind::ContentMatch)
            {
                let _ = shell::show_properties(&item.target);
            }
        }
    }

    fn draw_search_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        let bar_resp = ui.allocate_ui_with_layout(
            Vec2::new(SPOTLIGHT_WIDTH, SEARCH_BAR_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(18.0);

                // Crisp vector magnifying glass icon (PowerToys / macOS style)
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
                let icon_col = if self.query.is_empty() {
                    pal.text_muted
                } else {
                    pal.accent
                };
                draw_search_icon(ui.painter(), icon_rect.center(), icon_col);
                ui.add_space(10.0);

                let right_reserve = if self.query.is_empty() { 42.0 } else { 66.0 };
                let avail = (SPOTLIGHT_WIDTH - 18.0 - 22.0 - 10.0 - right_reserve).max(160.0);
                let resp = ui.add_sized(
                    Vec2::new(avail, 30.0),
                    egui::TextEdit::singleline(&mut self.query)
                        .frame(egui::Frame::NONE)
                        .vertical_align(Align::Center)
                        .font(egui::FontId::proportional(19.0))
                        .hint_text(RichText::new("Tìm kiếm...").color(pal.text_muted))
                        .lock_focus(true),
                );

                if (self.focus_input || self.focus_retries > 0) && !self.show_settings {
                    resp.request_focus();
                    if self.select_all_input {
                        if let Some(mut state) = egui::TextEdit::load_state(ctx, resp.id) {
                            let ccursor = egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(self.query.chars().count()),
                            );
                            state.cursor.set_char_range(Some(ccursor));
                            state.store(ctx, resp.id);
                        }
                        self.select_all_input = false;
                    }
                    self.focus_input = false;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(16.0);
                    let pointer_in_bar = ctx.input(|i| {
                        i.pointer
                            .hover_pos()
                            .is_some_and(|p| p.y >= 0.0 && p.y <= SEARCH_BAR_HEIGHT)
                    });
                    if pointer_in_bar || self.show_settings {
                        let gear_col = if self.show_settings {
                            pal.accent
                        } else {
                            pal.text_muted
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new("⚙").size(16.0).color(gear_col))
                                    .frame(false),
                            )
                            .on_hover_text(format!("Cài đặt ({})", self.config.settings_hotkey))
                            .clicked()
                        {
                            self.show_settings = !self.show_settings;
                            if self.show_settings {
                                self.engine.load_index_config();
                                self.autostart_state = autostart::get_state();
                            } else {
                                self.focus_input = true;
                            }
                        }
                    }

                    if !self.query.is_empty() {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").size(18.0).color(pal.text_muted),
                                )
                                .frame(false),
                            )
                            .on_hover_text("Xóa (Esc)")
                            .clicked()
                        {
                            self.query.clear();
                            self.results.clear();
                            self.selected_idx = 0;
                            self.focus_input = true;
                        }
                    }
                });
            },
        );
        let _ = bar_resp;
    }

    fn draw_results_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        if self.results.is_empty() {
            let (rect, _) = ui.allocate_exact_size(
                Vec2::new(SPOTLIGHT_WIDTH, EMPTY_RESULTS_HEIGHT),
                Sense::hover(),
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Không tìm thấy kết quả",
                egui::FontId::proportional(13.5),
                pal.text_muted,
            );
            return;
        }

        let max_list_h = (MAX_VISIBLE_ROWS as f32) * ROW_HEIGHT + LIST_PAD_V * 2.0;
        let list_h = ((self.results.len() as f32) * ROW_HEIGHT + LIST_PAD_V * 2.0).min(max_list_h);

        let mut activate_idx: Option<(usize, bool)> = None;
        let mut copy_idx: Option<usize> = None;

        egui::ScrollArea::vertical()
            .id_salt("results_scroll")
            .max_height(list_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add_space(LIST_PAD_V);
                let row_w = SPOTLIGHT_WIDTH - 14.0;
                for (idx, item) in self.results.iter().enumerate() {
                    let is_sel = idx == self.selected_idx;
                    let (outer, resp) =
                        ui.allocate_exact_size(Vec2::new(SPOTLIGHT_WIDTH, ROW_HEIGHT), Sense::click());
                    if is_sel && self.scroll_to_selected {
                        resp.scroll_to_me(Some(Align::Center));
                        self.scroll_to_selected = false;
                    }

                    let row_rect = egui::Rect::from_center_size(
                        outer.center(),
                        Vec2::new(row_w, ROW_HEIGHT - 4.0),
                    );
                    let is_hovered = resp.hovered();
                    let sel_t = ctx.animate_bool_with_time(
                        ui.scope_id().with(("sel", idx)),
                        is_sel,
                        0.08,
                    );
                    let hov_t = ctx.animate_bool_with_time(
                        ui.scope_id().with(("hov", idx)),
                        is_hovered && !is_sel,
                        0.07,
                    );
                    let fill = if sel_t > 0.01 {
                        pal.selected.linear_multiply(sel_t)
                    } else if hov_t > 0.01 {
                        pal.surface_hover.linear_multiply(hov_t)
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter()
                        .rect_filled(row_rect, CornerRadius::same(7), fill);

                    // Signature Windows 11 / PowerToys Run left accent indicator bar (animated height)
                    if sel_t > 0.05 {
                        let bh = 22.0 * sel_t;
                        let bar = egui::Rect::from_min_size(
                            egui::pos2(row_rect.min.x + 2.0, row_rect.center().y - bh * 0.5),
                            Vec2::new(3.0, bh),
                        );
                        ui.painter()
                            .rect_filled(bar, CornerRadius::same(2), pal.accent);
                    }

                    // Real Windows icon (cached async), falling back to a crisp badge for CALC/SYS/WEB/CLIP
                    let icon_slot_x = row_rect.min.x + 14.0;
                    let icon_slot_w = 34.0;
                    let icon_rect = egui::Rect::from_center_size(
                        egui::pos2(icon_slot_x + icon_slot_w * 0.5, row_rect.center().y),
                        Vec2::new(30.0, 30.0),
                    );
                    if let Some(tex_id) = self.icons.get_or_request(item) {
                        ui.painter().image(
                            tex_id,
                            icon_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        let b_rect = egui::Rect::from_center_size(
                            icon_rect.center(),
                            Vec2::new(36.0, 22.0),
                        );
                        ui.painter().rect_filled(
                            b_rect,
                            CornerRadius::same(6),
                            badge_color(item.kind),
                        );
                        ui.painter().text(
                            b_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            item.kind.badge(),
                            egui::FontId::proportional(9.5),
                            Color32::WHITE,
                        );
                    }
                    let b_rect = icon_rect;

                    // Optional right-side info / quick buttons on active row
                    let can_reveal = matches!(
                        item.kind,
                        ItemKind::File | ItemKind::Folder | ItemKind::ContentMatch
                    );
                    let mut right_edge = row_rect.max.x - 12.0;

                    if is_sel || is_hovered {
                        // Mini "Copy" pill
                        let copy_rect = egui::Rect::from_min_size(
                            egui::pos2(right_edge - 46.0, row_rect.center().y - 11.0),
                            Vec2::new(46.0, 22.0),
                        );
                        let copy_resp =
                            ui.interact(copy_rect, ui.scope_id().with(("cp", idx)), Sense::click());
                        ui.painter().rect_filled(
                            copy_rect,
                            CornerRadius::same(5),
                            if copy_resp.hovered() {
                                pal.border
                            } else {
                                pal.surface
                            },
                        );
                        ui.painter().text(
                            copy_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Copy",
                            egui::FontId::proportional(10.5),
                            pal.text_muted,
                        );
                        if copy_resp.clicked() {
                            copy_idx = Some(idx);
                        }
                        right_edge -= 52.0;

                        if can_reveal {
                            let dir_rect = egui::Rect::from_min_size(
                                egui::pos2(right_edge - 62.0, row_rect.center().y - 11.0),
                                Vec2::new(62.0, 22.0),
                            );
                            let dir_resp =
                                ui.interact(dir_rect, ui.scope_id().with(("dir", idx)), Sense::click());
                            ui.painter().rect_filled(
                                dir_rect,
                                CornerRadius::same(5),
                                if dir_resp.hovered() {
                                    pal.border
                                } else {
                                    pal.surface
                                },
                            );
                            ui.painter().text(
                                dir_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "Thư mục",
                                egui::FontId::proportional(10.5),
                                pal.text_muted,
                            );
                            if dir_resp.clicked() {
                                activate_idx = Some((idx, true));
                            }
                            right_edge -= 68.0;
                        }
                    } else if let Some(sz) = item.size_bytes {
                        let sz_str = format_bytes(sz);
                        ui.painter().text(
                            egui::pos2(right_edge, row_rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            &sz_str,
                            egui::FontId::proportional(11.0),
                            pal.text_muted,
                        );
                        right_edge -= 68.0;
                    }

                    // Title + subtitle truncated cleanly by pixel width
                    let text_left = b_rect.max.x + 12.0;
                    let text_w = (right_edge - text_left - 8.0).max(80.0);

                    let title_size = if item.kind == ItemKind::Calculator {
                        17.0
                    } else {
                        14.0
                    };
                    let title_color = if item.kind == ItemKind::Calculator {
                        pal.accent
                    } else {
                        pal.text
                    };
                    paint_truncated_line(
                        ui,
                        egui::pos2(text_left, row_rect.min.y + 8.0),
                        text_w,
                        &item.title,
                        egui::FontId::proportional(title_size),
                        title_color,
                    );

                    let sub_line = item.subtitle.lines().next().unwrap_or("");
                    paint_truncated_line(
                        ui,
                        egui::pos2(text_left, row_rect.min.y + 28.0),
                        text_w,
                        sub_line,
                        egui::FontId::proportional(11.5),
                        pal.text_muted,
                    );

                    if resp.clicked() && activate_idx.is_none() && copy_idx.is_none() {
                        activate_idx = Some((idx, false));
                    }
                }
                ui.add_space(LIST_PAD_V);
            });

        if let Some(i) = copy_idx {
            if let Some(item) = self.results.get(i).cloned() {
                match self.engine.clipboard.copy_to_system(&item.target) {
                    Ok(()) => self.set_toast("Đã sao chép vào Clipboard", false),
                    Err(e) => self.set_toast(e, true),
                }
            }
        } else if let Some((i, reveal)) = activate_idx {
            self.selected_idx = i;
            if let Some(item) = self.results.get(i).cloned() {
                self.activate_result(&item, ctx, reveal);
            }
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        let avail_h = (HEIGHT_SETTINGS - SEARCH_BAR_HEIGHT - 1.0).max(200.0);

        egui::Frame::NONE
            .fill(pal.bg)
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                ui.set_min_height(avail_h - 32.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Cài đặt SearchFile").size(16.0).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Đóng (Esc)").clicked() {
                            self.show_settings = false;
                            self.recording = RecordingTarget::None;
                            self.focus_input = true;
                        }
                    });
                });
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (SettingsTab::General, "Chung"),
                        (SettingsTab::Files, "Chỉ mục File"),
                        (SettingsTab::Content, "Nội dung File"),
                        (SettingsTab::Clipboard, "Clipboard"),
                    ] {
                        let active = self.settings_tab == tab;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .color(if active { Color32::WHITE } else { pal.text }),
                        )
                        .fill(if active { pal.accent } else { pal.surface });
                        if ui.add(btn).clicked() {
                            self.settings_tab = tab;
                        }
                    }
                });
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height((avail_h - 110.0).max(160.0))
                    .show(ui, |ui| match self.settings_tab {
                        SettingsTab::General => self.draw_settings_general(ui, ctx),
                        SettingsTab::Files => self.draw_settings_files(ui),
                        SettingsTab::Content => self.draw_settings_content(ui),
                        SettingsTab::Clipboard => self.draw_settings_clipboard(ui),
                    });
            });
    }

    fn draw_settings_general(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;

        let rec_open = self.recording == RecordingTarget::OpenHotkey;
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(145.0, 20.0),
                egui::Label::new("Phím tắt mở nhanh:"),
            );
            let label = if rec_open {
                "Nhấn tổ hợp phím... (Esc hủy)".to_string()
            } else {
                format!("{}  (Đổi)", self.config.hotkey)
            };
            let btn = egui::Button::new(RichText::new(label).color(Color32::WHITE))
                .fill(if rec_open { pal.warn } else { pal.accent });
            if ui.add(btn).clicked() {
                self.recording = if rec_open {
                    RecordingTarget::None
                } else {
                    RecordingTarget::OpenHotkey
                };
            }
            if ui.button("Mặc định Ctrl+Space").clicked() {
                self.recording = RecordingTarget::None;
                self.daemon.send(DaemonCmd::UpdateHotkey("Ctrl+Space".into()));
            }
        });
        ui.add_space(6.0);

        let rec_settings = self.recording == RecordingTarget::SettingsHotkey;
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(145.0, 20.0),
                egui::Label::new("Phím tắt mở Cài đặt:"),
            );
            let label = if rec_settings {
                "Nhấn tổ hợp phím... (Esc hủy)".to_string()
            } else {
                format!("{}  (Đổi)", self.config.settings_hotkey)
            };
            let btn = egui::Button::new(RichText::new(label).color(Color32::WHITE))
                .fill(if rec_settings { pal.warn } else { pal.accent });
            if ui.add(btn).clicked() {
                self.recording = if rec_settings {
                    RecordingTarget::None
                } else {
                    RecordingTarget::SettingsHotkey
                };
            }
            if ui.button("Mặc định Ctrl+,").clicked() {
                self.recording = RecordingTarget::None;
                self.config.settings_hotkey = "Ctrl+,".into();
                let _ = self.config.save();
                self.set_toast("Đã đặt lại phím mở Cài đặt: Ctrl+,", false);
            }
        });
        ui.add_space(10.0);

        // Autostart
        match self.autostart_state {
            AutostartState::EnabledAllUsers => {
                ui.label(
                    RichText::new("✓ Khởi động cùng Windows: Đã bật cho toàn máy (bởi bộ cài hệ thống)")
                        .color(pal.ok),
                );
            }
            _ => {
                let mut checked = self.autostart_state.is_enabled();
                if ui.checkbox(&mut checked, "Khởi động cùng Windows (ẩn trong System Tray)").changed() {
                    self.toggle_autostart();
                }
            }
        }
        ui.add_space(10.0);

        // Theme
        ui.horizontal(|ui| {
            ui.label("Giao diện:");
            for mode in [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light] {
                if ui.selectable_label(self.config.theme == mode, mode.label_vi()).clicked() {
                    self.config.theme = mode;
                    let _ = self.config.save();
                    self.dark_mode = resolve_dark(mode);
                    self.palette = apply_theme(ctx, self.dark_mode);
                    if let Some(hwnd) = self.hwnd {
                        win_window::set_dark_frame(hwnd, self.dark_mode);
                    }
                }
            }
        });
        ui.add_space(10.0);

        // Web search engine
        ui.horizontal(|ui| {
            ui.label("Công cụ tìm kiếm web:");
            for eng in [SearchEngineKind::Google, SearchEngineKind::Bing, SearchEngineKind::DuckDuckGo] {
                if ui
                    .selectable_label(self.config.web_search_engine == eng, eng.label())
                    .clicked()
                {
                    self.config.web_search_engine = eng;
                    let _ = self.config.save();
                    self.engine.update_app_config(self.config.clone());
                }
            }
        });
        ui.add_space(10.0);

        // Max results
        ui.horizontal(|ui| {
            ui.label("Số kết quả tối đa:");
            let mut max_r = self.config.max_results;
            if ui.add(egui::DragValue::new(&mut max_r).range(10..=200)).changed() {
                self.config.max_results = max_r;
                let _ = self.config.save();
                self.engine.update_app_config(self.config.clone());
            }
        });
        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);

        // Service info & install/uninstall
        let (mode_txt, mode_col) = match self.stats.backend_mode {
            BackendMode::Service => ("Đang kết nối Windows Service (SearchFile)", pal.ok),
            BackendMode::Standalone => ("Chế độ độc lập (chưa cài hoặc Service đang tắt)", pal.warn),
            BackendMode::Connecting => ("Đang kết nối lại Windows Service...", pal.warn),
        };
        ui.label(RichText::new(format!("Trạng thái nền: {mode_txt}")).color(mode_col));
        let total_items = self.stats.file_count + self.stats.folder_count;
        let mut idx_line = format!(
            "Đã lập chỉ mục: {} mục • {} tài liệu",
            format_count(total_items),
            format_count(self.stats.content_doc_count)
        );
        if self.stats.is_scanning_files {
            idx_line.push_str(" (đang quét file...)");
        } else if self.stats.is_indexing_content {
            idx_line.push_str(" (đang index nội dung...)");
        }
        ui.label(RichText::new(idx_line).size(12.0).color(pal.text_muted));
        ui.label(
            RichText::new("Tiền tố lọc nhanh:  f: file  •  in: nội dung  •  app: ứng dụng  •  bm: bookmark  •  cb: clipboard  •  >: hệ thống  •  g: web")
                .size(11.5)
                .color(pal.text_muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Mở services.msc").clicked() {
                let _ = shell::run_system_action("sys:services");
            }
            if installer::is_installed() {
                if ui
                    .add(egui::Button::new(RichText::new("Gỡ cài đặt SearchFile").color(pal.danger)))
                    .clicked()
                {
                    let _ = installer::relaunch_exe_elevated(INSTALL_EXE, "--uninstall");
                }
            } else if ui.button("Cài đặt như Windows Service...").clicked() {
                let _ = installer::relaunch_elevated("--install");
            }
        });
    }

    fn draw_settings_files(&mut self, ui: &mut egui::Ui) {
        ui.label("Thư mục / ổ đĩa quét tên file (mỗi dòng 1 đường dẫn; để trống = tự quét toàn bộ ổ C:, D:, USB):");
        ui.add(
            egui::TextEdit::multiline(&mut self.index_roots_text)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .font(egui::FontId::monospace(12.0)),
        );
        ui.add_space(8.0);
        ui.label("Thư mục loại trừ (mỗi dòng 1 tên thư mục hoặc đường dẫn con):");
        ui.add(
            egui::TextEdit::multiline(&mut self.excluded_dirs_text)
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .font(egui::FontId::monospace(12.0)),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Lưu cấu hình chỉ mục").clicked() {
                self.index_cfg.index_roots = split_lines(&self.index_roots_text);
                self.index_cfg.excluded_dirs = split_lines(&self.excluded_dirs_text);
                self.engine.update_index_config(self.index_cfg.clone());
            }
            if ui.button("Quét lại file ngay").clicked() {
                self.engine.trigger_reindex_files();
            }
        });
    }

    fn draw_settings_content(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(
            &mut self.index_cfg.content_enabled,
            "Bật lập chỉ mục nội dung bên trong file (tantivy)",
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Giới hạn dung lượng file tối đa (MB):");
            ui.add(egui::DragValue::new(&mut self.index_cfg.max_file_mb).range(1..=200));
        });
        ui.add_space(6.0);
        ui.label(r"Thư mục index nội dung (mỗi dòng 1 đường dẫn, hỗ trợ dạng C:\Users\*\Documents):");
        ui.add(
            egui::TextEdit::multiline(&mut self.content_roots_text)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .font(egui::FontId::monospace(12.0)),
        );
        ui.add_space(6.0);
        ui.label("Thư mục loại trừ nội dung (mỗi dòng 1 tên):");
        ui.add(
            egui::TextEdit::multiline(&mut self.content_excluded_text)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .font(egui::FontId::monospace(12.0)),
        );
        ui.add_space(6.0);
        ui.label("Định dạng file hỗ trợ (ngăn cách bởi dấu phẩy):");
        ui.add(
            egui::TextEdit::multiline(&mut self.content_exts_text)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .font(egui::FontId::monospace(11.5)),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Lưu cấu hình nội dung").clicked() {
                self.index_cfg.content_roots = split_lines(&self.content_roots_text);
                self.index_cfg.content_excluded_dirs = split_lines(&self.content_excluded_text);
                self.index_cfg.content_extensions = self
                    .content_exts_text
                    .split([',', '\n', ' '])
                    .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                self.engine.update_index_config(self.index_cfg.clone());
            }
            if ui.button("Xây dựng lại chỉ mục nội dung").clicked() {
                self.engine.trigger_reindex_content();
            }
        });
    }

    fn draw_settings_clipboard(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        changed |= ui
            .checkbox(&mut self.config.clipboard.enabled, "Tự động lưu lịch sử Clipboard (văn bản)")
            .changed();
        changed |= ui
            .checkbox(&mut self.config.clipboard.persist, "Giữ lại lịch sử sau khi khởi động lại máy")
            .changed();
        ui.horizontal(|ui| {
            ui.label("Số mục tối đa:");
            changed |= ui
                .add(egui::DragValue::new(&mut self.config.clipboard.max_items).range(10..=1000))
                .changed();
        });
        if changed {
            let _ = self.config.save();
            self.engine.update_app_config(self.config.clone());
        }
        ui.add_space(12.0);
        if ui
            .add(egui::Button::new(
                RichText::new("Xóa toàn bộ lịch sử Clipboard").color(self.palette.danger),
            ))
            .clicked()
        {
            self.engine.clipboard.clear();
            self.set_toast("Đã xóa toàn bộ lịch sử Clipboard", false);
        }
    }

    fn draw_toast_bar(&self, ui: &mut egui::Ui) {
        let Some(toast) = &self.toast else {
            return;
        };
        if Instant::now() >= toast.expires_at {
            return;
        }
        let pal = self.palette;
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(SPOTLIGHT_WIDTH, TOAST_HEIGHT), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, pal.status_bg);
        let col = if toast.is_error { pal.danger } else { pal.ok };
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            &toast.message,
            egui::FontId::proportional(11.5),
            col,
        );
    }
}

impl eframe::App for SpotlightApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // One-time HWND initialization
        if self.hwnd.is_none() {
            if let Some(hwnd) = win_window::extract_hwnd_from_frame(frame) {
                self.hwnd = Some(hwnd);
                win_window::apply_spotlight_window_style(hwnd, self.dark_mode);
                if self.start_minimized {
                    win_window::hide_window(hwnd);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                } else {
                    self.show_window(&ctx);
                }
            }
        }

        self.process_events(&ctx);

        // Expire old toast
        if let Some(t) = &self.toast {
            if Instant::now() >= t.expires_at {
                self.toast = None;
            }
        }

        if !self.visible {
            return;
        }
        self.icons.poll(&ctx);

        // Track real focus (both egui & Win32 foreground) so the bar NEVER vanishes before gaining focus.
        let win_fg = self.hwnd.is_some_and(win_window::is_foreground);
        let is_focused = ctx.input(|i| i.focused) || win_fg;
        if is_focused {
            self.seen_focus = true;
            self.focus_retries = 0;
        } else if self.focus_retries > 0 && self.shown_at.elapsed() < Duration::from_millis(600) {
            if let Some(hwnd) = self.hwnd {
                win_window::force_focus(hwnd);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus_retries -= 1;
            ctx.request_repaint_after(Duration::from_millis(45));
        }

        // Auto-hide when:
        // 1. User clicks anywhere outside the search window (even if Windows blocked initial focus), OR
        // 2. User switches away (e.g. Alt+Tab) after the window genuinely gained focus.
        let is_recording = self.recording != RecordingTarget::None;
        let elapsed = self.shown_at.elapsed();

        // Smooth 95ms cubic ease-out fade-in when opening
        if self.current_alpha < 255 {
            let t = (elapsed.as_secs_f32() / 0.095).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let next_alpha = (eased * 255.0).round() as u8;
            if next_alpha != self.current_alpha {
                self.current_alpha = next_alpha;
                if let Some(hwnd) = self.hwnd {
                    win_window::set_window_alpha(hwnd, next_alpha);
                }
            }
            if next_alpha < 255 {
                ctx.request_repaint();
            }
        }

        let clicked_outside = !self.show_settings
            && !is_recording
            && elapsed > Duration::from_millis(250)
            && self.hwnd.is_some_and(win_window::is_mouse_clicked_outside);
        let lost_focus = self.seen_focus
            && !is_focused
            && !self.show_settings
            && !is_recording
            && elapsed > Duration::from_millis(300);

        if clicked_outside || lost_focus {
            self.hide_window(&ctx);
            return;
        }

        // Light poll while visible so click-outside closes instantaneously even when idle
        if !self.show_settings && !is_recording {
            ctx.request_repaint_after(Duration::from_millis(75));
        }

        // Periodically poll index stats while visible
        if self.last_stats_poll.elapsed() >= Duration::from_secs(2) {
            self.last_stats_poll = Instant::now();
            self.engine.poll_stats();
        }

        self.handle_keyboard(&ctx);

        // Debounce rapid typing (25ms) to avoid jittery height bounces while typing fast;
        // clear/filter changes dispatch immediately.
        if self.query != self.last_sent_query || self.tab_filter != self.last_sent_filter {
            if self.query.trim().is_empty() || self.tab_filter != self.last_sent_filter {
                self.query_dirty_since = None;
                self.dispatch_query();
            } else {
                let since = *self.query_dirty_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(25) {
                    self.query_dirty_since = None;
                    self.dispatch_query();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(12));
                }
            }
        }

        // Smooth exponential height interpolation for fluid PowerToys/Spotlight dropdown motion
        let target_h = self.desired_height();
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
        let diff = target_h - self.current_height;
        if diff.abs() <= 0.75 {
            self.current_height = target_h;
        } else {
            let factor = 1.0 - (-26.0 * dt).exp();
            self.current_height += diff * factor;
            ctx.request_repaint();
        }
        if (self.last_applied_height - self.current_height).abs() >= 0.75
            || (self.current_height == target_h && (self.last_applied_height - target_h).abs() > 0.1)
        {
            self.last_applied_height = self.current_height;
            let ppp = ctx.pixels_per_point();
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                SPOTLIGHT_WIDTH,
                self.current_height,
            )));
            if let Some(hwnd) = self.hwnd {
                win_window::resize_window(
                    hwnd,
                    (SPOTLIGHT_WIDTH * ppp).round() as i32,
                    (self.current_height * ppp).round() as i32,
                );
            }
        }

        let pal = self.palette;
        let show_dropdown = self.shows_dropdown();
        let show_toast = self.has_active_toast();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.bg))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                self.draw_search_bar(ui, &ctx);

                if self.show_settings || show_dropdown {
                    let (sep, _) =
                        ui.allocate_exact_size(Vec2::new(SPOTLIGHT_WIDTH, 1.0), Sense::hover());
                    ui.painter().rect_filled(sep, 0.0, pal.border);
                }

                if self.show_settings {
                    self.draw_settings(ui, &ctx);
                } else if show_dropdown {
                    self.draw_results_list(ui, &ctx);
                }

                if show_toast {
                    self.draw_toast_bar(ui);
                }
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.shutdown();
        self.daemon.send(DaemonCmd::Quit);
    }
}

/// Compact one-click installer/updater window shown when `SearchFile.exe` is launched
/// from outside `C:\Program Files\SearchFile\`.
pub struct InstallerApp {
    palette: Palette,
    installed: bool,
    status_msg: Option<String>,
    pub launch_standalone: bool,
}

impl InstallerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_vietnamese_fonts(&cc.egui_ctx);
        let dark = resolve_dark(ThemeMode::System);
        let palette = apply_theme(&cc.egui_ctx, dark);
        Self {
            palette,
            installed: installer::is_installed(),
            status_msg: None,
            launch_standalone: false,
        }
    }
}

impl eframe::App for InstallerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let pal = self.palette;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.bg).inner_margin(Margin::symmetric(28, 20)))
            .show(ui, |ui| {
                let full_w = ui.available_width();
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("🔍").size(34.0).color(pal.accent));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("{APP_NAME}  v{APP_VERSION}"))
                            .size(21.0)
                            .strong()
                            .color(pal.text),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Tìm kiếm nhanh kiểu macOS Spotlight cho Windows")
                            .size(13.0)
                            .color(pal.text_muted),
                    );
                });

                ui.add_space(14.0);
                egui::Frame::NONE
                    .fill(pal.surface)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width((full_w - 28.0).max(200.0));
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.label("• Nhấn Ctrl + Space (tùy chỉnh được) để tìm mọi lúc.");
                        ui.label("• Tìm file, ứng dụng, nội dung tài liệu, bookmark, clipboard, máy tính.");
                        ui.label("• Chạy ngầm dưới dạng Windows Service, tự khởi động cùng Windows.");
                    });

                ui.add_space(18.0);
                let primary = if self.installed {
                    "Cập nhật / Cài đặt lại SearchFile"
                } else {
                    "Cài đặt SearchFile (1 chạm)"
                };
                if ui
                    .add_sized(
                        Vec2::new(full_w, 40.0),
                        egui::Button::new(
                            RichText::new(primary).size(14.5).strong().color(Color32::WHITE),
                        )
                        .fill(pal.accent)
                        .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    match installer::relaunch_elevated("--install") {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.status_msg = Some(e),
                    }
                }

                ui.add_space(10.0);
                if self.installed {
                    ui.horizontal(|ui| {
                        let gap = 10.0;
                        ui.spacing_mut().item_spacing.x = gap;
                        let half = (full_w - gap) / 2.0;
                        if ui
                            .add_sized(
                                Vec2::new(half, 34.0),
                                egui::Button::new("Mở ứng dụng")
                                    .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            let _ = shell::open_target(INSTALL_EXE);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui
                            .add_sized(
                                Vec2::new(half, 34.0),
                                egui::Button::new(
                                    RichText::new("Gỡ cài đặt").color(pal.danger),
                                )
                                .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            match installer::relaunch_elevated("--uninstall") {
                                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                                Err(e) => self.status_msg = Some(e),
                            }
                        }
                    });
                } else if ui
                    .add_sized(
                        Vec2::new(full_w, 34.0),
                        egui::Button::new("Chạy thử không cần cài đặt")
                            .corner_radius(CornerRadius::same(7)),
                    )
                    .clicked()
                {
                    let exe = std::env::current_exe().ok();
                    if let Some(p) = exe {
                        let _ = std::process::Command::new(p).arg("--standalone").spawn();
                    }
                    self.launch_standalone = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }

                if let Some(msg) = &self.status_msg {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(msg).size(12.0).color(pal.danger));
                    });
                }
            });
    }
}

fn draw_search_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let r = 7.0;
    let c = center + Vec2::new(-1.5, -1.5);
    painter.circle_stroke(c, r, Stroke::new(1.8, color));
    let start = c + Vec2::new(r * 0.72, r * 0.72);
    let end = start + Vec2::new(5.0, 5.0);
    painter.line_segment([start, end], Stroke::new(1.9, color));
}

fn paint_truncated_line(
    ui: &egui::Ui,
    pos: egui::Pos2,
    max_width: f32,
    text: &str,
    font_id: egui::FontId,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font_id, color);
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(pos, galley, color);
}

fn split_lines(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
