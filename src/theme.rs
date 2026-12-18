use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use std::sync::Arc;

use crate::config::ThemeMode;
use crate::model::ItemKind;
use crate::platform::is_system_dark_mode;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub selected: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub status_bg: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg: Color32::from_rgb(32, 33, 36),
            surface: Color32::from_rgb(41, 42, 46),
            surface_hover: Color32::from_rgb(48, 50, 56),
            selected: Color32::from_rgb(52, 55, 64),
            border: Color32::from_rgb(62, 65, 74),
            text: Color32::from_rgb(241, 243, 248),
            text_muted: Color32::from_rgb(154, 160, 172),
            accent: Color32::from_rgb(59, 130, 246),
            accent_text: Color32::WHITE,
            status_bg: Color32::from_rgb(26, 27, 30),
            ok: Color32::from_rgb(34, 197, 94),
            warn: Color32::from_rgb(245, 158, 11),
            danger: Color32::from_rgb(239, 68, 68),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: Color32::from_rgb(252, 252, 253),
            surface: Color32::from_rgb(245, 246, 248),
            surface_hover: Color32::from_rgb(240, 242, 246),
            selected: Color32::from_rgb(235, 238, 245),
            border: Color32::from_rgb(222, 226, 233),
            text: Color32::from_rgb(24, 27, 32),
            text_muted: Color32::from_rgb(106, 114, 128),
            accent: Color32::from_rgb(37, 99, 235),
            accent_text: Color32::WHITE,
            status_bg: Color32::from_rgb(244, 245, 248),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(217, 119, 6),
            danger: Color32::from_rgb(220, 38, 38),
        }
    }
}

pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::System => is_system_dark_mode(),
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    }
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) -> Palette {
    let pal = if dark { Palette::dark() } else { Palette::light() };
    let mut visuals = if dark { Visuals::dark() } else { Visuals::light() };
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.bg;
    visuals.extreme_bg_color = pal.surface;
    visuals.faint_bg_color = pal.surface;
    visuals.widgets.noninteractive.bg_fill = pal.surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.inactive.bg_fill = pal.surface;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.hovered.bg_fill = pal.surface_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.active.bg_fill = pal.accent;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.accent_text);
    visuals.selection.bg_fill = pal.accent.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, pal.accent);
    ctx.set_visuals(visuals);
    pal
}

/// Load Windows Segoe UI fonts so Vietnamese diacritics render crisply.
pub fn install_vietnamese_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("segoe_sym", r"C:\Windows\Fonts\seguisym.ttf"),
    ];
    let mut inserted = Vec::new();
    for (name, path) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            inserted.push(name.to_string());
        }
    }
    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        for (i, name) in inserted.iter().enumerate() {
            prop.insert(i, name.clone());
        }
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
            fonts
                .font_data
                .insert("consolas".to_string(), Arc::new(FontData::from_owned(bytes)));
            mono.insert(0, "consolas".to_string());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn badge_color(kind: ItemKind) -> Color32 {
    match kind {
        ItemKind::Calculator => Color32::from_rgb(168, 85, 247),
        ItemKind::App => Color32::from_rgb(59, 130, 246),
        ItemKind::SystemCmd => Color32::from_rgb(100, 116, 139),
        ItemKind::Folder => Color32::from_rgb(245, 158, 11),
        ItemKind::File => Color32::from_rgb(14, 165, 233),
        ItemKind::ContentMatch => Color32::from_rgb(16, 185, 129),
        ItemKind::Bookmark => Color32::from_rgb(236, 72, 153),
        ItemKind::Clipboard => Color32::from_rgb(249, 115, 22),
        ItemKind::WebSearch => Color32::from_rgb(99, 102, 241),
    }
}
