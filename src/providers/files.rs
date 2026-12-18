use crossbeam_channel::{Sender, unbounded};
use ignore::WalkBuilder;
use notify::RecursiveMode;
use notify_debouncer_mini::new_debouncer;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tracing::{info, warn};

use crate::config::IndexConfig;
use crate::model::{ItemKind, SearchResult};
use crate::platform::list_local_drives;
use crate::providers::content::ContentIndex;
use crate::search::matcher::FuzzyScorer;
use crate::search::normalize::fold_vietnamese;
use crate::service::is_visible_to_user;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub name_offset: u32,
    pub folded_name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: i64,
}

impl FileEntry {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let path_str = path.to_string_lossy().to_string();
        let name = path.file_name()?.to_string_lossy();
        let name_offset = path_str.len().saturating_sub(name.len()) as u32;
        let folded_name = fold_vietnamese(&name);
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Some(Self {
            path: path_str,
            name_offset,
            folded_name,
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified,
        })
    }

    pub fn name(&self) -> &str {
        let off = self.name_offset as usize;
        self.path.get(off..).unwrap_or(&self.path)
    }
}

pub struct FileIndex {
    entries: Arc<RwLock<Vec<FileEntry>>>,
    cache_path: PathBuf,
    config: Arc<RwLock<IndexConfig>>,
    content_index: Option<Arc<ContentIndex>>,
    shutdown: Arc<AtomicBool>,
    is_scanning: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    rescan_tx: Mutex<Option<Sender<()>>>,
}

impl FileIndex {
    pub fn new(
        cache_path: PathBuf,
        config: IndexConfig,
        content_index: Option<Arc<ContentIndex>>,
        shutdown: Arc<AtomicBool>,
    ) -> Self {
        Self {
            entries: Arc::new(RwLock::new(Vec::new())),
            cache_path,
            config: Arc::new(RwLock::new(config)),
            content_index,
            shutdown,
            is_scanning: Arc::new(AtomicBool::new(false)),
            last_error: Arc::new(Mutex::new(None)),
            rescan_tx: Mutex::new(None),
        }
    }

    pub fn start(self: &Arc<Self>) {
        let (tx, rx) = unbounded::<()>();
        *self.rescan_tx.lock().unwrap() = Some(tx.clone());

        let this = self.clone();
        std::thread::Builder::new()
            .name("file-indexer".into())
            .spawn(move || {
                // 1. Load compressed cache immediately so search works in < 1s after reboot
                this.load_cache();

                // 2. Start filesystem watcher in background
                let watcher_this = this.clone();
                std::thread::Builder::new()
                    .name("file-watcher".into())
                    .spawn(move || watcher_this.run_watcher())
                    .ok();

                // 3. Trigger initial background scan to stay 100% up-to-date
                let _ = tx.send(());

                while !this.shutdown.load(Ordering::SeqCst) {
                    match rx.recv_timeout(Duration::from_millis(500)) {
                        Ok(()) => {
                            // Drain duplicate triggers
                            while rx.try_recv().is_ok() {}
                            this.full_scan();
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();
    }

    pub fn trigger_rescan(&self) {
        if let Some(tx) = self.rescan_tx.lock().unwrap().as_ref() {
            let _ = tx.send(());
        }
    }

    pub fn update_config(&self, cfg: IndexConfig, rescan: bool) {
        *self.config.write().unwrap() = cfg;
        if rescan {
            self.trigger_rescan();
        }
    }

    pub fn stats(&self) -> (usize, usize, bool, Option<String>) {
        let entries = self.entries.read().unwrap();
        let folders = entries.iter().filter(|e| e.is_dir).count();
        let files = entries.len().saturating_sub(folders);
        let scanning = self.is_scanning.load(Ordering::Relaxed);
        let err = self.last_error.lock().unwrap().clone();
        (files, folders, scanning, err)
    }

    fn effective_roots(&self) -> Vec<PathBuf> {
        let cfg = self.config.read().unwrap();
        if cfg.index_roots.is_empty() {
            list_local_drives()
        } else {
            cfg.index_roots
                .iter()
                .map(|s| PathBuf::from(s.trim()))
                .filter(|p| p.exists())
                .collect()
        }
    }

    fn load_cache(&self) {
        let Ok(compressed) = std::fs::read(&self.cache_path) else {
            return;
        };
        match lz4_flex::decompress_size_prepended(&compressed)
            .ok()
            .and_then(|raw| bincode::deserialize::<Vec<FileEntry>>(&raw).ok())
        {
            Some(loaded) => {
                info!("Loaded {} cached file entries", loaded.len());
                *self.entries.write().unwrap() = loaded;
            }
            None => {
                warn!("Failed to decode file index cache, will rebuild");
            }
        }
    }

    pub fn save_cache(&self) {
        let entries = self.entries.read().unwrap().clone();
        if entries.is_empty() {
            return;
        }
        if let Some(parent) = self.cache_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(raw) = bincode::serialize(&entries) {
            let compressed = lz4_flex::compress_prepend_size(&raw);
            let tmp = self.cache_path.with_extension("bin.tmp");
            if std::fs::write(&tmp, &compressed).is_ok() {
                let _ = std::fs::rename(&tmp, &self.cache_path);
            }
        }
    }

    fn full_scan(&self) {
        if self.is_scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let start = std::time::Instant::now();
        let roots = self.effective_roots();
        let excluded: Vec<String> = self
            .config
            .read()
            .unwrap()
            .excluded_dirs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        info!("Starting multi-threaded file scan on roots: {:?}", roots);
        let collected = Arc::new(Mutex::new(Vec::<FileEntry>::with_capacity(200_000)));
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8).max(2))
            .unwrap_or(4);

        for root in roots {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            let excluded_arc = Arc::new(excluded.clone());
            let collected_clone = collected.clone();
            let shutdown_clone = self.shutdown.clone();

            let mut builder = WalkBuilder::new(&root);
            builder
                .hidden(false)
                .ignore(false)
                .git_ignore(false)
                .git_global(false)
                .git_exclude(false)
                .parents(false)
                .follow_links(false)
                .threads(threads)
                .filter_entry(move |entry| {
                    if shutdown_clone.load(Ordering::Relaxed) {
                        return false;
                    }
                    if entry.depth() == 0 {
                        return true;
                    }
                    let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
                    if !is_dir {
                        return true;
                    }
                    let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    let path_lower = entry.path().to_string_lossy().to_ascii_lowercase();
                    !excluded_arc.iter().any(|ex| {
                        if ex.contains('\\') || ex.contains('/') {
                            path_lower.contains(ex)
                        } else {
                            name_lower == *ex
                        }
                    })
                });

            builder.build_parallel().run(|| {
                let collected_local = collected_clone.clone();
                let mut batch = Vec::<FileEntry>::with_capacity(2048);
                let shutdown_inner = self.shutdown.clone();
                Box::new(move |res| {
                    if shutdown_inner.load(Ordering::Relaxed) {
                        return ignore::WalkState::Quit;
                    }
                    if let Ok(entry) = res {
                        if entry.depth() > 0 {
                            if let Ok(meta) = entry.metadata() {
                                let path_str = entry.path().to_string_lossy().to_string();
                                let name = entry.file_name().to_string_lossy();
                                let name_offset =
                                    path_str.len().saturating_sub(name.len()) as u32;
                                let folded_name = fold_vietnamese(&name);
                                let modified = meta
                                    .modified()
                                    .ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs() as i64)
                                    .unwrap_or(0);
                                let is_dir = meta.is_dir();
                                batch.push(FileEntry {
                                    path: path_str,
                                    name_offset,
                                    folded_name,
                                    is_dir,
                                    size: if is_dir { 0 } else { meta.len() },
                                    modified,
                                });
                                if batch.len() >= 2048 {
                                    collected_local.lock().unwrap().append(&mut batch);
                                }
                            }
                        }
                    }
                    ignore::WalkState::Continue
                })
            });
        }

        if !self.shutdown.load(Ordering::SeqCst) {
            let final_entries = std::mem::take(&mut *collected.lock().unwrap());
            let count = final_entries.len();
            *self.entries.write().unwrap() = final_entries;
            *self.last_error.lock().unwrap() = None;
            info!(
                "File scan finished: {} entries in {:.2}s",
                count,
                start.elapsed().as_secs_f32()
            );
            self.save_cache();
        }

        self.is_scanning.store(false, Ordering::SeqCst);
    }

    fn run_watcher(self: Arc<Self>) {
        let this = self.clone();
        let (ev_tx, ev_rx) = unbounded::<Option<Vec<PathBuf>>>();

        let Ok(mut debouncer) = new_debouncer(
            Duration::from_millis(500),
            move |res: notify_debouncer_mini::DebounceEventResult| {
                if let Ok(batch) = res {
                    match batch {
                        notify_debouncer_mini::DebouncedEventBatch::Events(events) => {
                            let paths: Vec<PathBuf> = events.into_iter().map(|e| e.path).collect();
                            let _ = ev_tx.send(Some(paths));
                        }
                        notify_debouncer_mini::DebouncedEventBatch::Rescan => {
                            let _ = ev_tx.send(None);
                        }
                        _ => {}
                    }
                }
            },
        ) else {
            warn!("Failed to initialize filesystem watcher");
            return;
        };

        let roots = this.effective_roots();
        for root in &roots {
            if let Err(e) = debouncer.watcher().watch(root, RecursiveMode::Recursive) {
                warn!("Could not watch {}: {e}", root.display());
            } else {
                info!("Watching {} for real-time updates", root.display());
            }
        }

        while !this.shutdown.load(Ordering::SeqCst) {
            match ev_rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Some(paths)) => this.apply_fs_changes(paths),
                Ok(None) => this.trigger_rescan(),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn apply_fs_changes(&self, paths: Vec<PathBuf>) {
        let excluded: Vec<String> = self
            .config
            .read()
            .unwrap()
            .excluded_dirs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let mut unique = HashSet::new();
        let mut to_remove = HashSet::new();
        let mut to_upsert = Vec::new();
        let mut content_updates = Vec::new();

        for p in paths {
            let s = p.to_string_lossy().to_string();
            let lower = s.to_ascii_lowercase();
            if !unique.insert(lower.clone()) {
                continue;
            }
            if is_excluded_path(&lower, &excluded) {
                continue;
            }
            if p.exists() {
                if let Some(entry) = FileEntry::from_path(&p) {
                    if !entry.is_dir {
                        content_updates.push(p.clone());
                    }
                    to_remove.insert(lower);
                    to_upsert.push(entry);
                }
            } else {
                to_remove.insert(lower);
                content_updates.push(p.clone());
            }
        }

        if !to_remove.is_empty() || !to_upsert.is_empty() {
            let mut entries = self.entries.write().unwrap();
            if !to_remove.is_empty() {
                entries.retain(|e| !to_remove.contains(&e.path.to_ascii_lowercase()));
            }
            entries.extend(to_upsert);
        }

        if let Some(content) = &self.content_index {
            for p in content_updates {
                content.notify_path_changed(p);
            }
        }
    }

    pub fn search(
        &self,
        orig_query: &str,
        folded_query: &str,
        limit: usize,
        user_home: Option<&str>,
    ) -> Vec<SearchResult> {
        if folded_query.is_empty() {
            return Vec::new();
        }
        let entries = self.entries.read().unwrap();
        let query_chars: Vec<char> = folded_query.chars().collect();
        let use_fuzzy = query_chars.len() >= 2;
        let per_chunk_limit = (limit * 2).max(40);

        let scored: Vec<(i64, usize)> = if entries.len() > 8_000 {
            entries
                .par_chunks(16_384)
                .enumerate()
                .flat_map_iter(|(chunk_idx, chunk)| {
                    let base = chunk_idx * 16_384;
                    let mut scorer = FuzzyScorer::new();
                    let mut local = Vec::with_capacity(per_chunk_limit + 1);
                    for (i, e) in chunk.iter().enumerate() {
                        if let Some(s) =
                            score_entry(&mut scorer, e, orig_query, folded_query, &query_chars, use_fuzzy)
                        {
                            local.push((s, base + i));
                        }
                    }
                    if local.len() > per_chunk_limit {
                        local.select_nth_unstable_by(per_chunk_limit, |a, b| b.0.cmp(&a.0));
                        local.truncate(per_chunk_limit);
                    }
                    local.into_iter()
                })
                .collect()
        } else {
            let mut scorer = FuzzyScorer::new();
            entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    score_entry(&mut scorer, e, orig_query, folded_query, &query_chars, use_fuzzy)
                        .map(|s| (s, i))
                })
                .collect()
        };

        let mut scored = scored;
        scored.sort_unstable_by(|a, b| b.0.cmp(&a.0));

        let mut out = Vec::with_capacity(limit);
        for (s, idx) in scored {
            let e = &entries[idx];
            if !is_visible_to_user(&e.path, user_home) {
                continue;
            }
            let kind = if e.is_dir {
                ItemKind::Folder
            } else {
                ItemKind::File
            };
            out.push(SearchResult {
                id: format!("file:{}", e.path.to_ascii_lowercase()),
                kind,
                title: e.name().to_string(),
                subtitle: e.path.clone(),
                target: e.path.clone(),
                snippet: None,
                score: s + kind.priority_boost(),
                size_bytes: if e.is_dir { None } else { Some(e.size) },
                modified_ts: Some(e.modified),
                is_uwp: false,
                requires_confirm: false,
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }
}

fn score_entry(
    scorer: &mut FuzzyScorer,
    e: &FileEntry,
    orig_query: &str,
    folded_query: &str,
    query_chars: &[char],
    use_fuzzy: bool,
) -> Option<i64> {
    // Cheap subsequence pre-filter before calling nucleo-matcher (massive speedup on 500k files)
    if !is_subsequence(query_chars, &e.folded_name) {
        return None;
    }
    if !use_fuzzy && !e.folded_name.contains(folded_query) {
        return None;
    }
    scorer.score_with_original(orig_query, folded_query, e.name(), &e.folded_name)
}

#[inline]
fn is_subsequence(needle: &[char], haystack: &str) -> bool {
    let mut it = needle.iter();
    let Some(mut cur) = it.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == *cur {
            match it.next() {
                Some(next) => cur = next,
                None => return true,
            }
        }
    }
    false
}

fn is_excluded_path(path_lower: &str, excluded: &[String]) -> bool {
    for ex in excluded {
        if ex.contains('\\') || ex.contains('/') {
            if path_lower.contains(ex) {
                return true;
            }
        } else {
            let seg = format!("\\{ex}\\");
            if path_lower.contains(&seg) || path_lower.ends_with(&format!("\\{ex}")) {
                return true;
            }
        }
    }
    false
}
