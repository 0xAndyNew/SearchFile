use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::model::{APP_NAME, FrecencyMap};

pub const SERVICE_DATA_DIR: &str = r"C:\ProgramData\SearchFile";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label_vi(self) -> &'static str {
        match self {
            ThemeMode::System => "Theo hệ thống",
            ThemeMode::Dark => "Tối",
            ThemeMode::Light => "Sáng",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SearchEngineKind {
    #[default]
    Google,
    Bing,
    DuckDuckGo,
}

impl SearchEngineKind {
    pub fn label(self) -> &'static str {
        match self {
            SearchEngineKind::Google => "Google",
            SearchEngineKind::Bing => "Bing",
            SearchEngineKind::DuckDuckGo => "DuckDuckGo",
        }
    }

    pub fn build_url(self, query: &str) -> String {
        let encoded = urlencoding::encode(query);
        match self {
            SearchEngineKind::Google => format!("https://www.google.com/search?q={encoded}"),
            SearchEngineKind::Bing => format!("https://www.bing.com/search?q={encoded}"),
            SearchEngineKind::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardConfig {
    pub enabled: bool,
    pub max_items: usize,
    pub persist: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 100,
            persist: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexConfig {
    /// Empty means auto-detect all fixed drives (C:\, D:\, ...)
    pub index_roots: Vec<String>,
    /// Directory names or lowercase path prefixes to skip when indexing filenames
    pub excluded_dirs: Vec<String>,
    pub content_enabled: bool,
    /// Supports simple `C:\Users\*\Documents` wildcard
    pub content_roots: Vec<String>,
    pub content_excluded_dirs: Vec<String>,
    pub max_file_mb: u64,
    pub content_extensions: Vec<String>,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            index_roots: Vec::new(),
            excluded_dirs: vec![
                "$Recycle.Bin".into(),
                "System Volume Information".into(),
                "Windows\\WinSxS\\Temp".into(),
                "node_modules".into(),
            ],
            content_enabled: true,
            content_roots: default_content_roots(false),
            content_excluded_dirs: vec![
                "Windows".into(),
                "Program Files".into(),
                "Program Files (x86)".into(),
                "ProgramData".into(),
                "AppData".into(),
                "$Recycle.Bin".into(),
                "System Volume Information".into(),
                "node_modules".into(),
                ".git".into(),
                "target".into(),
                "dist".into(),
                "build".into(),
                ".venv".into(),
                "__pycache__".into(),
            ],
            max_file_mb: 10,
            content_extensions: vec![
                "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "toml", "yaml", "yml",
                "xml", "html", "htm", "css", "scss", "js", "jsx", "ts", "tsx", "rs", "py", "go",
                "java", "kt", "c", "cpp", "cc", "h", "hpp", "cs", "php", "rb", "sql", "sh", "ps1",
                "bat", "cmd", "ini", "cfg", "conf", "docx", "xlsx", "pptx", "pdf",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

pub fn default_content_roots(for_service: bool) -> Vec<String> {
    let mut roots = Vec::new();
    if for_service {
        roots.push(r"C:\Users\*\Documents".into());
        roots.push(r"C:\Users\*\Desktop".into());
        roots.push(r"C:\Users\*\Downloads".into());
    } else if let Some(base) = BaseDirs::new() {
        let home = base.home_dir();
        for sub in ["Documents", "Desktop", "Downloads"] {
            let p = home.join(sub);
            if p.exists() {
                roots.push(p.to_string_lossy().to_string());
            }
        }
    }
    if Path::new(r"D:\").exists() {
        roots.push(r"D:\".into());
    }
    roots
}

impl IndexConfig {
    pub fn default_for_service() -> Self {
        let mut cfg = Self::default();
        cfg.content_roots = default_content_roots(true);
        cfg
    }

    pub fn load_from(path: &Path, for_service: bool) -> Self {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|_| {
                if for_service {
                    Self::default_for_service()
                } else {
                    Self::default()
                }
            }),
            Err(_) => {
                if for_service {
                    Self::default_for_service()
                } else {
                    Self::default()
                }
            }
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let s = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| e.to_string())
    }
}

fn default_settings_hotkey() -> String {
    "Ctrl+,".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub hotkey: String,
    #[serde(default = "default_settings_hotkey")]
    pub settings_hotkey: String,
    pub theme: ThemeMode,
    pub autostart: bool,
    pub max_results: usize,
    pub clipboard: ClipboardConfig,
    pub web_search_engine: SearchEngineKind,
    #[serde(default)]
    pub local_index: IndexConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Space".into(),
            settings_hotkey: default_settings_hotkey(),
            theme: ThemeMode::System,
            autostart: false,
            max_results: 50,
            clipboard: ClipboardConfig::default(),
            web_search_engine: SearchEngineKind::Google,
            local_index: IndexConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let path = user_config_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = user_config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let s = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| e.to_string())
    }
}

pub fn user_config_dir() -> PathBuf {
    BaseDirs::new()
        .map(|b| b.config_dir().join(APP_NAME))
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\SearchFile\user_config"))
}

pub fn user_data_dir() -> PathBuf {
    BaseDirs::new()
        .map(|b| b.data_local_dir().join(APP_NAME))
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\SearchFile\user_data"))
}

pub fn user_home_dir() -> Option<String> {
    BaseDirs::new().map(|b| b.home_dir().to_string_lossy().to_string())
}

pub fn user_config_path() -> PathBuf {
    user_config_dir().join("config.toml")
}

pub fn frecency_path() -> PathBuf {
    user_data_dir().join("frecency.json")
}

pub fn clipboard_path() -> PathBuf {
    user_data_dir().join("clipboard.json")
}

pub fn service_data_dir() -> PathBuf {
    PathBuf::from(SERVICE_DATA_DIR)
}

pub fn service_config_path() -> PathBuf {
    service_data_dir().join("service_config.toml")
}

pub fn load_frecency() -> FrecencyMap {
    let path = frecency_path();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_frecency(map: &FrecencyMap) {
    let path = frecency_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(s) = serde_json::to_string(map) {
        let _ = std::fs::write(path, s);
    }
}

/// Expand simple `C:\Users\*\Documents` style wildcards into existing directories.
pub fn expand_root_patterns(patterns: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for pat in patterns {
        let trimmed = pat.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(star_idx) = trimmed.find('*') {
            let prefix = &trimmed[..star_idx];
            let suffix = trimmed[star_idx + 1..].trim_start_matches(['\\', '/']);
            let base = Path::new(prefix.trim_end_matches(['\\', '/']));
            if let Ok(entries) = std::fs::read_dir(base) {
                for entry in entries.flatten() {
                    let ft = match entry.file_type() {
                        Ok(ft) => ft,
                        Err(_) => continue,
                    };
                    if !ft.is_dir() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if matches!(name.as_str(), "default" | "default user" | "all users") {
                        continue;
                    }
                    let candidate = if suffix.is_empty() {
                        entry.path()
                    } else {
                        entry.path().join(suffix)
                    };
                    if candidate.exists() && candidate.is_dir() {
                        out.push(candidate);
                    }
                }
            }
        } else {
            let p = PathBuf::from(trimmed);
            if p.exists() {
                out.push(p);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
