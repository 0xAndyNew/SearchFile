use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const APP_NAME: &str = "SearchFile";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    Calculator,
    App,
    SystemCmd,
    Folder,
    File,
    ContentMatch,
    Bookmark,
    Clipboard,
    WebSearch,
}

impl ItemKind {
    pub fn badge(self) -> &'static str {
        match self {
            ItemKind::Calculator => "CALC",
            ItemKind::App => "APP",
            ItemKind::SystemCmd => "SYS",
            ItemKind::Folder => "DIR",
            ItemKind::File => "FILE",
            ItemKind::ContentMatch => "TXT",
            ItemKind::Bookmark => "WEB",
            ItemKind::Clipboard => "CLIP",
            ItemKind::WebSearch => "FIND",
        }
    }

    #[allow(dead_code)]
    pub fn label_vi(self) -> &'static str {
        match self {
            ItemKind::Calculator => "Máy tính",
            ItemKind::App => "Ứng dụng",
            ItemKind::SystemCmd => "Hệ thống",
            ItemKind::Folder => "Thư mục",
            ItemKind::File => "Tệp tin",
            ItemKind::ContentMatch => "Nội dung tệp",
            ItemKind::Bookmark => "Bookmark",
            ItemKind::Clipboard => "Clipboard",
            ItemKind::WebSearch => "Tìm kiếm web",
        }
    }

    pub fn priority_boost(self) -> i64 {
        match self {
            ItemKind::Calculator => 1_000_000,
            ItemKind::App => 4_000,
            ItemKind::SystemCmd => 3_500,
            ItemKind::Folder => 1_600,
            ItemKind::File => 1_400,
            ItemKind::Bookmark => 1_200,
            ItemKind::ContentMatch => 900,
            ItemKind::Clipboard => 800,
            ItemKind::WebSearch => -1_000_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SearchFilter {
    #[default]
    All,
    Files,
    Apps,
    Content,
    Bookmarks,
    Clipboard,
    System,
}

impl SearchFilter {
    pub const ALL_TABS: &'static [SearchFilter] = &[
        SearchFilter::All,
        SearchFilter::Files,
        SearchFilter::Apps,
        SearchFilter::Content,
        SearchFilter::Bookmarks,
        SearchFilter::Clipboard,
    ];

    #[allow(dead_code)]
    pub fn label_vi(self) -> &'static str {
        match self {
            SearchFilter::All => "Tất cả",
            SearchFilter::Files => "File",
            SearchFilter::Apps => "Ứng dụng",
            SearchFilter::Content => "Nội dung",
            SearchFilter::Bookmarks => "Bookmark",
            SearchFilter::Clipboard => "Clipboard",
            SearchFilter::System => "Hệ thống",
        }
    }

    pub fn next(self) -> Self {
        let tabs = Self::ALL_TABS;
        let idx = tabs.iter().position(|&t| t == self).unwrap_or(0);
        tabs[(idx + 1) % tabs.len()]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub target: String,
    pub snippet: Option<String>,
    pub score: i64,
    pub size_bytes: Option<u64>,
    pub modified_ts: Option<i64>,
    /// True for UWP apps launched via `explorer.exe shell:AppsFolder\<target>`
    pub is_uwp: bool,
    /// True for dangerous commands (Shutdown/Restart/EmptyRecycleBin) requiring 2nd Enter
    pub requires_confirm: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BackendMode {
    Service,
    #[default]
    Standalone,
    Connecting,
}

impl BackendMode {
    pub fn label(self) -> &'static str {
        match self {
            BackendMode::Service => "Service",
            BackendMode::Standalone => "Độc lập",
            BackendMode::Connecting => "Đang kết nối...",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IndexStats {
    pub file_count: usize,
    pub folder_count: usize,
    pub content_doc_count: usize,
    pub is_scanning_files: bool,
    pub is_indexing_content: bool,
    pub backend_mode: BackendMode,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRecord {
    pub count: u32,
    pub last_used_ts: i64,
}

pub type FrecencyMap = HashMap<String, UsageRecord>;

#[derive(Debug, Clone)]
pub enum AppEvent {
    ToggleWindow,
    ShowWindow,
    OpenSettings,
    Quit,
    TriggerReindex,
    ToggleAutostart,
    HotkeyUpdateResult {
        hotkey: String,
        result: Result<(), String>,
    },
    ClipboardChanged(String),
    SearchCompleted {
        generation: u64,
        results: Vec<SearchResult>,
        #[allow(dead_code)]
        is_final: bool,
    },
    StatsUpdated(IndexStats),
    IndexConfigLoaded(crate::config::IndexConfig),
    Toast {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub enum DaemonCmd {
    UpdateHotkey(String),
    UpdateTrayStatus {
        hotkey: String,
        backend_label: String,
        autostart: bool,
    },
    Quit,
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_timestamp(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    // Simple UTC->local offset approximation using standard Unix epoch days/seconds (civil_from_days)
    let local_offset = current_utc_offset_secs();
    let adjusted = ts + local_offset;
    let days = adjusted.div_euclid(86_400);
    let secs_of_day = adjusted.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{day:02}/{month:02}/{year:04} {hour:02}:{min:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn current_utc_offset_secs() -> i64 {
    // Use Win32 GetTimeZoneInformation for accurate local offset
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut tzi = TIME_ZONE_INFORMATION::default();
    let id = unsafe { GetTimeZoneInformation(&mut tzi) };
    let bias_mins = match id {
        2 => tzi.Bias + tzi.DaylightBias,
        1 => tzi.Bias + tzi.StandardBias,
        _ => tzi.Bias,
    };
    -(bias_mins as i64) * 60
}

pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
