use directories::BaseDirs;
use ignore::WalkBuilder;
use serde_json::Value;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, RwLock};
use tracing::warn;

use crate::model::{ItemKind, SearchResult};
use crate::platform::shell::CREATE_NO_WINDOW;
use crate::search::matcher::FuzzyScorer;
use crate::search::normalize::fold_vietnamese;

#[derive(Debug, Clone)]
struct AppEntry {
    name: String,
    folded_name: String,
    target: String,
    subtitle: String,
    is_uwp: bool,
}

pub struct AppProvider {
    entries: Arc<RwLock<Vec<AppEntry>>>,
}

impl Default for AppProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AppProvider {
    pub fn new() -> Self {
        let p = Self {
            entries: Arc::new(RwLock::new(Vec::new())),
        };
        p.reload_async();
        p
    }

    pub fn reload_async(&self) {
        let entries = self.entries.clone();
        std::thread::Builder::new()
            .name("app-scanner".into())
            .spawn(move || {
                let mut map: HashMap<String, AppEntry> = HashMap::new();
                scan_shortcut_dirs(&mut map);
                // Publish shortcut apps immediately before waiting on Get-StartApps
                *entries.write().unwrap() = map.values().cloned().collect();

                scan_uwp_apps(&mut map);
                *entries.write().unwrap() = map.values().cloned().collect();
            })
            .ok();
    }

    pub fn search(&self, orig_query: &str, folded_query: &str, limit: usize) -> Vec<SearchResult> {
        let entries = self.entries.read().unwrap();
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();

        for app in entries.iter() {
            if let Some(s) = scorer.score_with_original(
                orig_query,
                folded_query,
                &app.name,
                &app.folded_name,
            ) {
                out.push(SearchResult {
                    id: format!("app:{}", app.target.to_ascii_lowercase()),
                    kind: ItemKind::App,
                    title: app.name.clone(),
                    subtitle: app.subtitle.clone(),
                    target: app.target.clone(),
                    snippet: None,
                    score: s + ItemKind::App.priority_boost(),
                    size_bytes: None,
                    modified_ts: None,
                    is_uwp: app.is_uwp,
                    requires_confirm: false,
                });
            }
        }

        out.sort_by(|a, b| b.score.cmp(&a.score));
        out.truncate(limit);
        out
    }
}

fn scan_shortcut_dirs(map: &mut HashMap<String, AppEntry>) {
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs"),
    ];
    if let Some(base) = BaseDirs::new() {
        dirs.push(base.config_dir().join(r"Microsoft\Windows\Start Menu\Programs"));
        dirs.push(base.home_dir().join("Desktop"));
    }

    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        for entry in WalkBuilder::new(&dir)
            .hidden(false)
            .ignore(false)
            .git_ignore(false)
            .max_depth(Some(5))
            .build()
            .flatten()
        {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms" | "exe") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let name = stem.trim().to_string();
            let lower = name.to_ascii_lowercase();
            // Skip noisy uninstall/readme shortcuts
            if lower.contains("uninstall") || lower.starts_with("gỡ cài đặt") || lower == "readme" {
                continue;
            }
            let folded = fold_vietnamese(&name);
            let target = path.to_string_lossy().to_string();
            map.entry(folded.clone()).or_insert_with(|| AppEntry {
                name,
                folded_name: folded,
                subtitle: target.clone(),
                target,
                is_uwp: false,
            });
        }
    }
}

fn scan_uwp_apps(map: &mut HashMap<String, AppEntry>) {
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; Get-StartApps | Select-Object Name,AppID | ConvertTo-Json -Compress",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let Ok(out) = output else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed: Result<Value, _> = serde_json::from_str(text.trim());
    let Ok(val) = parsed else {
        warn!("Failed to parse Get-StartApps JSON");
        return;
    };

    let items: Vec<&Value> = match &val {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![&val],
        _ => return,
    };

    for item in items {
        let Some(name) = item.get("Name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(app_id) = item.get("AppID").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = name.trim();
        let app_id = app_id.trim();
        if name.is_empty() || app_id.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("uninstall") {
            continue;
        }
        let folded = fold_vietnamese(name);
        map.entry(folded.clone()).or_insert_with(|| AppEntry {
            name: name.to_string(),
            folded_name: folded,
            target: app_id.to_string(),
            subtitle: "Ứng dụng Windows".to_string(),
            is_uwp: true,
        });
    }
}
