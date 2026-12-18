use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    Mutex, RwLock,
};

use crate::config::{ClipboardConfig, clipboard_path};
use crate::model::{ItemKind, SearchResult, format_timestamp, now_unix_secs};
use crate::search::matcher::FuzzyScorer;
use crate::search::normalize::fold_vietnamese;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub text: String,
    pub timestamp: i64,
}

pub struct ClipboardProvider {
    entries: RwLock<VecDeque<ClipboardEntry>>,
    config: RwLock<ClipboardConfig>,
    storage_path: PathBuf,
    ignore_next: Mutex<Option<String>>,
}

impl ClipboardProvider {
    pub fn new(config: ClipboardConfig) -> Self {
        Self::with_path(config, clipboard_path())
    }

    pub fn with_path(config: ClipboardConfig, storage_path: PathBuf) -> Self {
        let mut entries = if config.persist {
            std::fs::read_to_string(&storage_path)
                .ok()
                .and_then(|s| serde_json::from_str::<VecDeque<ClipboardEntry>>(&s).ok())
                .unwrap_or_default()
        } else {
            VecDeque::new()
        };
        entries.truncate(config.max_items);
        Self {
            entries: RwLock::new(entries),
            config: RwLock::new(config),
            storage_path,
            ignore_next: Mutex::new(None),
        }
    }

    pub fn update_config(&self, cfg: ClipboardConfig) {
        let persist = cfg.persist;
        let max_items = cfg.max_items;
        *self.config.write().unwrap() = cfg;
        {
            let mut entries = self.entries.write().unwrap();
            entries.truncate(max_items);
        }
        if persist {
            self.save();
        } else {
            let _ = std::fs::remove_file(&self.storage_path);
        }
    }

    pub fn push(&self, text: String) {
        let cfg = self.config.read().unwrap().clone();
        if !cfg.enabled || cfg.max_items == 0 {
            return;
        }
        if text.trim().is_empty() || text.len() > 256 * 1024 {
            return;
        }
        {
            let mut ign = self.ignore_next.lock().unwrap();
            if ign.as_deref() == Some(text.as_str()) {
                *ign = None;
                return;
            }
        }
        {
            let mut entries = self.entries.write().unwrap();
            entries.retain(|e| e.text != text);
            entries.push_front(ClipboardEntry {
                text,
                timestamp: now_unix_secs(),
            });
            while entries.len() > cfg.max_items {
                entries.pop_back();
            }
        }
        if cfg.persist {
            self.save();
        }
    }

    pub fn copy_to_system(&self, text: &str) -> Result<(), String> {
        *self.ignore_next.lock().unwrap() = Some(text.to_string());
        let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        cb.set_text(text.to_string()).map_err(|e| e.to_string())
    }

    pub fn clear(&self) {
        self.entries.write().unwrap().clear();
        let _ = std::fs::remove_file(&self.storage_path);
    }

    pub fn save(&self) {
        let entries = self.entries.read().unwrap();
        if let Some(parent) = self.storage_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(s) = serde_json::to_string(&*entries) {
            let _ = std::fs::write(&self.storage_path, s);
        }
    }

    pub fn search(&self, orig_query: &str, folded_query: &str, limit: usize) -> Vec<SearchResult> {
        let entries = self.entries.read().unwrap();
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();

        for (idx, e) in entries.iter().enumerate() {
            let folded = fold_vietnamese(&e.text);
            let s = if folded_query.is_empty() {
                Some(10_000 - (idx as i64) * 10)
            } else {
                scorer
                    .score_with_original(orig_query, folded_query, &e.text, &folded)
                    .map(|base| base - (idx as i64) * 5)
            };
            if let Some(score) = s {
                let single_line: String = e
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ↵ ");
                let title = truncate_chars(&single_line, 80);
                let ts_str = format_timestamp(e.timestamp);
                let subtitle = if ts_str.is_empty() {
                    "Clipboard • Enter để sao chép lại".to_string()
                } else {
                    format!("{ts_str}  •  Enter để sao chép lại")
                };
                out.push(SearchResult {
                    id: format!("cb:{}:{idx}", e.timestamp),
                    kind: ItemKind::Clipboard,
                    title,
                    subtitle,
                    target: e.text.clone(),
                    snippet: Some(truncate_chars(&e.text, 2000)),
                    score: score + ItemKind::Clipboard.priority_boost(),
                    size_bytes: Some(e.text.len() as u64),
                    modified_ts: Some(e.timestamp),
                    is_uwp: false,
                    requires_confirm: false,
                });
            }
        }

        out.sort_by(|a, b| b.score.cmp(&a.score));
        out.truncate(limit);
        out
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn dedupe_limit_and_persist() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("clip.json");
        let cfg = ClipboardConfig {
            enabled: true,
            max_items: 3,
            persist: true,
        };
        let p = ClipboardProvider::with_path(cfg.clone(), path.clone());
        p.push("first".into());
        p.push("second".into());
        p.push("first".into()); // should move to front, not duplicate
        p.push("third".into());
        p.push("fourth".into()); // drops "second"

        let all = p.search("", "", 10);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].target, "fourth");
        assert_eq!(all[1].target, "third");
        assert_eq!(all[2].target, "first");

        // Reload from disk
        let p2 = ClipboardProvider::with_path(cfg, path);
        let hits = p2.search("thi", "thi", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].target, "third");
    }
}
