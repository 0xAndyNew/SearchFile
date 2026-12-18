use directories::BaseDirs;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::model::{ItemKind, SearchResult};
use crate::search::matcher::FuzzyScorer;
use crate::search::normalize::fold_vietnamese;

#[derive(Debug, Clone)]
pub struct BookmarkEntry {
    pub title: String,
    pub folded_title: String,
    pub url: String,
    pub folded_url: String,
    pub browser: String,
}

pub struct BookmarkProvider {
    entries: RwLock<Vec<BookmarkEntry>>,
}

impl Default for BookmarkProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl BookmarkProvider {
    pub fn new() -> Self {
        let p = Self {
            entries: RwLock::new(Vec::new()),
        };
        p.reload();
        p
    }

    pub fn reload(&self) {
        let mut all = Vec::new();
        let Some(base) = BaseDirs::new() else {
            return;
        };
        let local = base.data_local_dir();
        let browsers = [
            ("Chrome", r"Google\Chrome\User Data"),
            ("Edge", r"Microsoft\Edge\User Data"),
            ("Brave", r"BraveSoftware\Brave-Browser\User Data"),
            ("Cốc Cốc", r"CocCoc\Browser\User Data"),
        ];

        for (browser_name, rel) in browsers {
            let user_data = local.join(rel);
            for bm_file in find_bookmark_files(&user_data) {
                if let Ok(content) = std::fs::read_to_string(&bm_file) {
                    parse_chromium_bookmarks(&content, browser_name, &mut all);
                }
            }
        }

        // Deduplicate by URL
        let mut seen = std::collections::HashSet::new();
        all.retain(|b| seen.insert(b.url.clone()));
        *self.entries.write().unwrap() = all;
    }

    pub fn search(&self, orig_query: &str, folded_query: &str, limit: usize) -> Vec<SearchResult> {
        let entries = self.entries.read().unwrap();
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();

        for b in entries.iter() {
            let title_s =
                scorer.score_with_original(orig_query, folded_query, &b.title, &b.folded_title);
            let url_s = scorer.score_folded(folded_query, &b.folded_url).map(|s| s - 800);
            let best = match (title_s, url_s) {
                (Some(a), Some(c)) => Some(a.max(c)),
                (Some(a), None) => Some(a),
                (None, Some(c)) => Some(c),
                (None, None) => None,
            };
            if let Some(s) = best {
                out.push(SearchResult {
                    id: format!("bm:{}", b.url),
                    kind: ItemKind::Bookmark,
                    title: if b.title.is_empty() {
                        b.url.clone()
                    } else {
                        b.title.clone()
                    },
                    subtitle: format!("{}  •  {}", b.browser, b.url),
                    target: b.url.clone(),
                    snippet: Some(b.url.clone()),
                    score: s + ItemKind::Bookmark.priority_boost(),
                    size_bytes: None,
                    modified_ts: None,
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

fn find_bookmark_files(user_data: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(rd) = std::fs::read_dir(user_data) else {
        return files;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "Default" || name.starts_with("Profile ") {
            let candidate = entry.path().join("Bookmarks");
            if candidate.is_file() {
                files.push(candidate);
            }
        }
    }
    files
}

pub fn parse_chromium_bookmarks(json_str: &str, browser: &str, out: &mut Vec<BookmarkEntry>) {
    let Ok(val) = serde_json::from_str::<Value>(json_str) else {
        return;
    };
    let Some(roots) = val.get("roots").and_then(|r| r.as_object()) else {
        return;
    };
    for (_key, node) in roots {
        walk_node(node, browser, out);
    }
}

fn walk_node(node: &Value, browser: &str, out: &mut Vec<BookmarkEntry>) {
    let kind = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "url" {
        if let Some(url) = node.get("url").and_then(|v| v.as_str()) {
            let title = node
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            out.push(BookmarkEntry {
                folded_title: fold_vietnamese(&title),
                folded_url: url.to_ascii_lowercase(),
                title,
                url: url.to_string(),
                browser: browser.to_string(),
            });
        }
    }
    if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
        for child in children {
            walk_node(child, browser, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_chromium_json() {
        let sample = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "name": "Bookmarks bar",
                    "children": [
                        { "type": "url", "name": "Rust Lang", "url": "https://www.rust-lang.org/" },
                        {
                            "type": "folder",
                            "name": "Docs",
                            "children": [
                                { "type": "url", "name": "Tài liệu egui", "url": "https://docs.rs/egui" }
                            ]
                        }
                    ]
                }
            }
        }"#;
        let mut out = Vec::new();
        parse_chromium_bookmarks(sample, "Chrome", &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "Rust Lang");
        assert_eq!(out[1].folded_title, "tai lieu egui");
    }
}
