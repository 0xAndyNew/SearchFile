use crossbeam_channel::{Sender, unbounded};
use ignore::WalkBuilder;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, STORED, STRING, Schema, TEXT, Value};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};
use tracing::{info, warn};
use zip::ZipArchive;

use crate::config::{IndexConfig, expand_root_patterns};
use crate::model::{ItemKind, SearchResult};
use crate::search::normalize::fold_vietnamese;
use crate::service::is_visible_to_user;

const MAX_EXTRACTED_CHARS: usize = 400_000;
const EXCERPT_CHARS: usize = 260;

enum ContentMsg {
    FullSync,
    Rebuild,
    PathChanged(PathBuf),
}

struct Fields {
    path: Field,
    filename: Field,
    excerpt: Field,
    body: Field,
    body_folded: Field,
    mtime: Field,
    size: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut sb = Schema::builder();
    let path = sb.add_text_field("path", STRING | STORED);
    let filename = sb.add_text_field("filename", TEXT | STORED);
    let excerpt = sb.add_text_field("excerpt", STORED);
    let body = sb.add_text_field("body", TEXT);
    let body_folded = sb.add_text_field("body_folded", TEXT);
    let mtime = sb.add_i64_field("mtime", STORED);
    let size = sb.add_u64_field("size", STORED);
    (
        sb.build(),
        Fields {
            path,
            filename,
            excerpt,
            body,
            body_folded,
            mtime,
            size,
        },
    )
}

pub struct ContentIndex {
    index_dir: PathBuf,
    meta_path: PathBuf,
    config: Arc<RwLock<IndexConfig>>,
    shutdown: Arc<AtomicBool>,
    is_indexing: Arc<AtomicBool>,
    doc_count: Arc<AtomicUsize>,
    last_error: Arc<Mutex<Option<String>>>,
    reader: Arc<RwLock<Option<(Index, IndexReader)>>>,
    tx: Mutex<Option<Sender<ContentMsg>>>,
}

impl ContentIndex {
    pub fn new(index_dir: PathBuf, config: IndexConfig, shutdown: Arc<AtomicBool>) -> Self {
        let meta_path = index_dir
            .parent()
            .unwrap_or(&index_dir)
            .join("content_files_meta.json");
        Self {
            index_dir,
            meta_path,
            config: Arc::new(RwLock::new(config)),
            shutdown,
            is_indexing: Arc::new(AtomicBool::new(false)),
            doc_count: Arc::new(AtomicUsize::new(0)),
            last_error: Arc::new(Mutex::new(None)),
            reader: Arc::new(RwLock::new(None)),
            tx: Mutex::new(None),
        }
    }

    pub fn start(self: &Arc<Self>) {
        let (tx, rx) = unbounded::<ContentMsg>();
        *self.tx.lock().unwrap() = Some(tx.clone());

        let this = self.clone();
        std::thread::Builder::new()
            .name("content-indexer".into())
            .spawn(move || {
                lower_thread_priority();
                if let Err(e) = this.open_or_create_index(false) {
                    warn!("ContentIndex init failed: {e}");
                    *this.last_error.lock().unwrap() = Some(e);
                    return;
                }
                let mut meta = this.load_meta();
                this.doc_count.store(meta.len(), Ordering::Relaxed);

                // Small delay so file name scan finishes first
                for _ in 0..10 {
                    if this.shutdown.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                let _ = tx.send(ContentMsg::FullSync);

                let mut pending_paths: HashSet<PathBuf> = HashSet::new();
                while !this.shutdown.load(Ordering::SeqCst) {
                    match rx.recv_timeout(Duration::from_millis(800)) {
                        Ok(ContentMsg::FullSync) => {
                            if this.config.read().unwrap().content_enabled {
                                this.sync_all(&mut meta);
                            }
                        }
                        Ok(ContentMsg::Rebuild) => {
                            meta.clear();
                            let _ = this.open_or_create_index(true);
                            if this.config.read().unwrap().content_enabled {
                                this.sync_all(&mut meta);
                            } else {
                                this.save_meta(&meta);
                                this.doc_count.store(0, Ordering::Relaxed);
                            }
                        }
                        Ok(ContentMsg::PathChanged(p)) => {
                            pending_paths.insert(p);
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                            if !pending_paths.is_empty()
                                && this.config.read().unwrap().content_enabled
                            {
                                let batch: Vec<PathBuf> = pending_paths.drain().collect();
                                this.process_incremental(batch, &mut meta);
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
                this.save_meta(&meta);
            })
            .ok();
    }

    pub fn notify_path_changed(&self, path: PathBuf) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(ContentMsg::PathChanged(path));
        }
    }

    pub fn trigger_rebuild(&self) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(ContentMsg::Rebuild);
        }
    }

    pub fn update_config(&self, cfg: IndexConfig, rescan: bool) {
        let was_enabled = self.config.read().unwrap().content_enabled;
        let now_enabled = cfg.content_enabled;
        *self.config.write().unwrap() = cfg;
        if rescan && now_enabled {
            if let Some(tx) = self.tx.lock().unwrap().as_ref() {
                let _ = tx.send(ContentMsg::FullSync);
            }
        } else if was_enabled && !now_enabled {
            info!("Content indexing disabled");
        }
    }

    pub fn flush(&self) {
        // Worker thread saves meta.json on exit and commits in batches during indexing.
    }

    pub fn stats(&self) -> (usize, bool, Option<String>) {
        (
            self.doc_count.load(Ordering::Relaxed),
            self.is_indexing.load(Ordering::Relaxed),
            self.last_error.lock().unwrap().clone(),
        )
    }

    fn open_or_create_index(&self, wipe: bool) -> Result<(), String> {
        if wipe && self.index_dir.exists() {
            *self.reader.write().unwrap() = None;
            let _ = std::fs::remove_dir_all(&self.index_dir);
        }
        std::fs::create_dir_all(&self.index_dir).map_err(|e| e.to_string())?;
        let (schema, _) = build_schema();
        let index = Index::open_in_dir(&self.index_dir)
            .or_else(|_| Index::create_in_dir(&self.index_dir, schema))
            .map_err(|e| format!("Mở tantivy index: {e}"))?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .map_err(|e| format!("Tạo tantivy reader: {e}"))?;
        *self.reader.write().unwrap() = Some((index, reader));
        Ok(())
    }

    fn load_meta(&self) -> HashMap<String, (i64, u64)> {
        std::fs::read_to_string(&self.meta_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_meta(&self, meta: &HashMap<String, (i64, u64)>) {
        let _ = std::fs::create_dir_all(&self.index_dir);
        if let Ok(s) = serde_json::to_string(meta) {
            let _ = std::fs::write(&self.meta_path, s);
        }
    }

    fn create_writer(&self) -> Option<IndexWriter> {
        let guard = self.reader.read().unwrap();
        let (index, _) = guard.as_ref()?;
        index.writer_with_num_threads(2, 32 * 1024 * 1024).ok()
    }

    fn sync_all(&self, meta: &mut HashMap<String, (i64, u64)>) {
        if self.is_indexing.swap(true, Ordering::SeqCst) {
            return;
        }
        let cfg = self.config.read().unwrap().clone();
        let roots = expand_root_patterns(&cfg.content_roots);
        let excluded: HashSet<String> = cfg
            .content_excluded_dirs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        let exts: HashSet<String> = cfg
            .content_extensions
            .iter()
            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
            .collect();
        let max_bytes = cfg.max_file_mb.max(1) * 1024 * 1024;
        let (_, fields) = build_schema();

        let Some(mut writer) = self.create_writer() else {
            self.is_indexing.store(false, Ordering::SeqCst);
            return;
        };

        info!("Starting content index sync on {:?}", roots);
        let mut seen = HashSet::<String>::new();
        let mut pending_commits = 0usize;

        for root in roots {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            let excluded_clone = excluded.clone();
            for entry in WalkBuilder::new(&root)
                .hidden(false)
                .ignore(false)
                .git_ignore(false)
                .git_global(false)
                .git_exclude(false)
                .follow_links(false)
                .filter_entry(move |e| {
                    if e.depth() == 0 {
                        return true;
                    }
                    if e.file_type().is_some_and(|ft| ft.is_dir()) {
                        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                        return !excluded_clone.contains(&name);
                    }
                    true
                })
                .build()
                .flatten()
            {
                if self.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !exts.contains(&ext) {
                    continue;
                }
                let Ok(md) = entry.metadata() else {
                    continue;
                };
                let size = md.len();
                if size == 0 || size > max_bytes {
                    continue;
                }
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let path_str = path.to_string_lossy().to_string();
                seen.insert(path_str.clone());

                if meta.get(&path_str) == Some(&(mtime, size)) {
                    continue;
                }

                if let Some(text) = extract_text(path, &ext, max_bytes) {
                    index_document(&writer, &fields, &path_str, path, &text, mtime, size);
                    meta.insert(path_str, (mtime, size));
                    pending_commits += 1;
                    if pending_commits >= 150 {
                        let _ = writer.commit();
                        self.doc_count.store(meta.len(), Ordering::Relaxed);
                        self.save_meta(meta);
                        pending_commits = 0;
                    }
                }
            }
        }

        // Remove deleted files if we completed without shutdown
        if !self.shutdown.load(Ordering::SeqCst) {
            let deleted: Vec<String> = meta
                .keys()
                .filter(|k| !seen.contains(*k))
                .cloned()
                .collect();
            for p in deleted {
                writer.delete_term(Term::from_field_text(fields.path, &p));
                meta.remove(&p);
                pending_commits += 1;
            }
        }

        if pending_commits > 0 {
            let _ = writer.commit();
            self.save_meta(meta);
        }
        self.doc_count.store(meta.len(), Ordering::Relaxed);
        info!("Content index sync finished: {} docs", meta.len());
        self.is_indexing.store(false, Ordering::SeqCst);
    }

    fn process_incremental(&self, paths: Vec<PathBuf>, meta: &mut HashMap<String, (i64, u64)>) {
        let cfg = self.config.read().unwrap().clone();
        let roots = expand_root_patterns(&cfg.content_roots);
        let exts: HashSet<String> = cfg
            .content_extensions
            .iter()
            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
            .collect();
        let excluded: HashSet<String> = cfg
            .content_excluded_dirs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        let max_bytes = cfg.max_file_mb.max(1) * 1024 * 1024;
        let (_, fields) = build_schema();

        let Some(mut writer) = self.create_writer() else {
            return;
        };
        let mut changed = 0usize;

        for path in paths {
            let path_str = path.to_string_lossy().to_string();
            if !path.exists() {
                if meta.remove(&path_str).is_some() {
                    writer.delete_term(Term::from_field_text(fields.path, &path_str));
                    changed += 1;
                }
                continue;
            }
            if !roots.iter().any(|r| path.starts_with(r)) {
                continue;
            }
            if path.components().any(|c| {
                excluded.contains(&c.as_os_str().to_string_lossy().to_ascii_lowercase())
            }) {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !exts.contains(&ext) {
                continue;
            }
            let Ok(md) = std::fs::metadata(&path) else {
                continue;
            };
            if !md.is_file() || md.len() == 0 || md.len() > max_bytes {
                continue;
            }
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let size = md.len();
            if meta.get(&path_str) == Some(&(mtime, size)) {
                continue;
            }
            if let Some(text) = extract_text(&path, &ext, max_bytes) {
                index_document(&writer, &fields, &path_str, &path, &text, mtime, size);
                meta.insert(path_str, (mtime, size));
                changed += 1;
            }
        }

        if changed > 0 {
            let _ = writer.commit();
            self.doc_count.store(meta.len(), Ordering::Relaxed);
            self.save_meta(meta);
        }
    }

    pub fn search(
        &self,
        _orig_query: &str,
        folded_query: &str,
        limit: usize,
        user_home: Option<&str>,
    ) -> Vec<SearchResult> {
        if folded_query.trim().is_empty() {
            return Vec::new();
        }
        let guard = self.reader.read().unwrap();
        let Some((index, reader)) = guard.as_ref() else {
            return Vec::new();
        };
        let searcher = reader.searcher();
        let schema = index.schema();
        let Ok(f_path) = schema.get_field("path") else {
            return Vec::new();
        };
        let Ok(f_filename) = schema.get_field("filename") else {
            return Vec::new();
        };
        let Ok(f_excerpt) = schema.get_field("excerpt") else {
            return Vec::new();
        };
        let Ok(f_body_folded) = schema.get_field("body_folded") else {
            return Vec::new();
        };
        let Ok(f_mtime) = schema.get_field("mtime") else {
            return Vec::new();
        };
        let Ok(f_size) = schema.get_field("size") else {
            return Vec::new();
        };

        let mut parser = QueryParser::for_index(index, vec![f_body_folded, f_filename]);
        parser.set_conjunction_by_default();
        // Sanitize tantivy special syntax characters so user input never fails to parse
        let sanitized = sanitize_query(folded_query);
        if sanitized.is_empty() {
            return Vec::new();
        }
        let (query, _errors) = parser.parse_query_lenient(&sanitized);
        let Ok(top_docs) = searcher.search(&query, &TopDocs::with_limit(limit * 2).order_by_score()) else {
            return Vec::new();
        };

        let mut out = Vec::with_capacity(limit);
        for (bm25, addr) in top_docs {
            let Ok(doc) = searcher.doc::<TantivyDocument>(addr) else {
                continue;
            };
            let Some(path) = doc.get_first(f_path).and_then(|v| v.as_str()) else {
                continue;
            };
            if !is_visible_to_user(path, user_home) {
                continue;
            }
            let filename = doc
                .get_first(f_filename)
                .and_then(|v| v.as_str())
                .unwrap_or(path)
                .to_string();
            let stored_excerpt = doc
                .get_first(f_excerpt)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mtime = doc.get_first(f_mtime).and_then(|v| v.as_i64());
            let size = doc.get_first(f_size).and_then(|v| v.as_u64());

            let snippet = build_live_snippet(Path::new(path), folded_query).unwrap_or(stored_excerpt);
            let score = ((bm25 * 400.0) as i64).min(6_000) + ItemKind::ContentMatch.priority_boost();
            out.push(SearchResult {
                id: format!("content:{}", path.to_ascii_lowercase()),
                kind: ItemKind::ContentMatch,
                title: filename,
                subtitle: if snippet.is_empty() {
                    path.to_string()
                } else {
                    format!("{path}\n{snippet}")
                },
                target: path.to_string(),
                snippet: Some(snippet),
                score,
                size_bytes: size,
                modified_ts: mtime,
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

fn index_document(
    writer: &IndexWriter,
    fields: &Fields,
    path_str: &str,
    path: &Path,
    text: &str,
    mtime: i64,
    size: u64,
) {
    writer.delete_term(Term::from_field_text(fields.path, path_str));
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path_str.to_string());
    let truncated: String = text.chars().take(MAX_EXTRACTED_CHARS).collect();
    let folded = fold_vietnamese(&truncated);
    let excerpt: String = truncated
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(EXCERPT_CHARS)
        .collect();
    let _ = writer.add_document(doc!(
        fields.path => path_str,
        fields.filename => filename,
        fields.excerpt => excerpt,
        fields.body => truncated,
        fields.body_folded => folded,
        fields.mtime => mtime,
        fields.size => size,
    ));
}

pub fn extract_text(path: &Path, ext: &str, max_bytes: u64) -> Option<String> {
    match ext {
        "docx" | "xlsx" | "pptx" => extract_ooxml(path, ext),
        "pdf" => {
            let p = path.to_path_buf();
            std::panic::catch_unwind(move || pdf_extract::extract_text(&p).ok())
                .ok()
                .flatten()
        }
        _ => extract_plain_text(path, max_bytes),
    }
}

fn extract_plain_text(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let limit = max_bytes.min(2 * 1024 * 1024) as usize; // cap per-file plain read at 2 MB for speed
    let mut buf = Vec::with_capacity(limit.min(64 * 1024));
    f.by_ref().take(limit as u64).read_to_end(&mut buf).ok()?;
    // Skip binary files containing null bytes in the first 4 KB
    if buf.iter().take(4096).any(|&b| b == 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn extract_ooxml(path: &Path, ext: &str) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut out = String::new();

    let mut targets: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let Ok(name_cow) = entry.name() else {
            continue;
        };
        let name = name_cow.into_owned();
        let wanted = match ext {
            "docx" => name == "word/document.xml" || name.starts_with("word/header") || name.starts_with("word/footer"),
            "xlsx" => name == "xl/sharedStrings.xml",
            "pptx" => name.starts_with("ppt/slides/slide") && name.ends_with(".xml"),
            _ => false,
        };
        if wanted {
            targets.push(name);
        }
    }
    targets.sort();

    for name in targets {
        let Ok(mut entry) = archive.by_name(&name) else {
            continue;
        };
        let mut xml = String::new();
        if entry.by_ref().take(4 * 1024 * 1024).read_to_string(&mut xml).is_err() {
            continue;
        }
        let mut reader = Reader::from_str(&xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Text(e)) => {
                    let t: &str = e.as_ref();
                    let s = t.trim();
                    if !s.is_empty() {
                        if !out.is_empty() {
                            out.push(' ');
                        }
                        out.push_str(s);
                        if out.len() > MAX_EXTRACTED_CHARS * 2 {
                            return Some(out);
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }
    Some(out)
}

fn sanitize_query(q: &str) -> String {
    q.chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() || c == '_' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn build_live_snippet(path: &Path, folded_query: &str) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if matches!(ext.as_str(), "pdf" | "docx" | "xlsx" | "pptx") {
        return None;
    }
    let text = extract_plain_text(path, 512 * 1024)?;
    let first_word = folded_query.split_whitespace().next()?;
    let folded_lines = text.lines().find(|line| fold_vietnamese(line).contains(first_word))?;
    let cleaned = folded_lines.trim();
    let snippet: String = cleaned.chars().take(180).collect();
    if cleaned.chars().count() > 180 {
        Some(format!("{snippet}…"))
    } else {
        Some(snippet)
    }
}

fn lower_thread_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    #[test]
    fn extracts_and_searches_txt_and_docx_vietnamese() {
        let dir = tempdir().unwrap();
        let docs_dir = dir.path().join("docs");
        let idx_dir = dir.path().join("idx");
        std::fs::create_dir_all(&docs_dir).unwrap();

        // Plain text file with Vietnamese
        let txt_path = docs_dir.join("note.txt");
        std::fs::write(&txt_path, "Kế hoạch phát triển sản phẩm quý 4 năm 2026 rất quan trọng.").unwrap();

        // Minimal DOCX zip archive
        let docx_path = docs_dir.join("bao_cao.docx");
        {
            let f = File::create(&docx_path).unwrap();
            let mut zip = zip::ZipWriter::new(f);
            zip.start_file("word/document.xml", SimpleFileOptions::default()).unwrap();
            zip.write_all(
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                  <w:body><w:p><w:r><w:t>Báo cáo doanh thu đặc biệt tháng mười hai</w:t></w:r></w:p></w:body>
                </w:document>"#
                    .as_bytes(),
            )
            .unwrap();
            zip.finish().unwrap();
        }

        let mut cfg = IndexConfig::default();
        cfg.content_roots = vec![docs_dir.to_string_lossy().to_string()];
        cfg.content_excluded_dirs.clear();
        let shutdown = Arc::new(AtomicBool::new(false));
        let ci = ContentIndex::new(idx_dir, cfg, shutdown);
        ci.open_or_create_index(true).unwrap();
        let mut meta = HashMap::new();
        ci.sync_all(&mut meta);
        assert_eq!(meta.len(), 2);

        // Reload reader immediately for deterministic test assertion
        ci.reader.read().unwrap().as_ref().unwrap().1.reload().unwrap();

        // Search without Vietnamese diacritics
        let hits = ci.search("ke hoach", "ke hoach", 10, None);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].target.ends_with("note.txt"));

        let hits = ci.search("doanh thu dac biet", "doanh thu dac biet", 10, None);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].target.ends_with("bao_cao.docx"));
    }
}
