use crossbeam_channel::{Sender, unbounded};
use eframe::egui;
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use tracing::info;

use crate::config::{AppConfig, IndexConfig, load_frecency, save_frecency, user_data_dir, user_home_dir};
use crate::ipc::{IpcClient, IpcRequest, IpcResponse};
use crate::model::{
    AppEvent, BackendMode, FrecencyMap, IndexStats, ItemKind, SearchFilter, SearchResult,
    UsageRecord, now_unix_secs,
};
use crate::providers::apps::AppProvider;
use crate::providers::bookmarks::BookmarkProvider;
use crate::providers::calculator;
use crate::providers::clipboard::ClipboardProvider;
use crate::providers::system;
use crate::search::matcher::frecency_boost;
use crate::search::normalize::parse_query;
use crate::service::IndexingCore;

enum SearchCmd {
    Query {
        generation: u64,
        raw: String,
        tab_filter: SearchFilter,
    },
    PollStats,
    LoadIndexConfig,
    UpdateIndexConfig(IndexConfig),
    TriggerReindexFiles,
    TriggerReindexContent,
    ReloadUserProviders,
}

enum BackendState {
    Pipe,
    Local(Arc<IndexingCore>),
}

pub struct SearchEngine {
    cmd_tx: Sender<SearchCmd>,
    generation: Arc<AtomicU64>,
    pub clipboard: Arc<ClipboardProvider>,
    frecency: Arc<RwLock<FrecencyMap>>,
    app_config: Arc<RwLock<AppConfig>>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    shutdown: Arc<AtomicBool>,
}

impl SearchEngine {
    pub fn new(
        config: AppConfig,
        force_standalone: bool,
        event_tx: Sender<AppEvent>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<SearchCmd>();
        let generation = Arc::new(AtomicU64::new(0));
        let clipboard = Arc::new(ClipboardProvider::new(config.clipboard.clone()));
        let frecency = Arc::new(RwLock::new(load_frecency()));
        let app_config = Arc::new(RwLock::new(config.clone()));
        let egui_ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
        let shutdown = Arc::new(AtomicBool::new(false));

        let apps = Arc::new(AppProvider::new());
        let bookmarks = Arc::new(BookmarkProvider::new());

        let w_gen = generation.clone();
        let w_clip = clipboard.clone();
        let w_frec = frecency.clone();
        let w_cfg = app_config.clone();
        let w_ctx = egui_ctx.clone();
        let w_shutdown = shutdown.clone();
        let w_tx = event_tx.clone();
        let local_idx_cfg = config.local_index.clone();

        std::thread::Builder::new()
            .name("search-engine".into())
            .spawn(move || {
                let ipc = IpcClient;
                let mut backend = if !force_standalone && ipc.ping() {
                    info!("Connected to SearchFile Windows Service via Named Pipe");
                    BackendState::Pipe
                } else {
                    info!("Running SearchEngine in standalone local mode");
                    let core = Arc::new(IndexingCore::new(
                        user_data_dir(),
                        local_idx_cfg,
                        w_shutdown.clone(),
                    ));
                    core.start();
                    BackendState::Local(core)
                };

                let user_home = user_home_dir();
                let mut last_probe = std::time::Instant::now();

                let emit = |ev: AppEvent| {
                    let _ = w_tx.send(ev);
                    if let Some(c) = w_ctx.lock().unwrap().as_ref() {
                        c.request_repaint();
                    }
                };

                // Emit initial stats & index config
                emit(AppEvent::StatsUpdated(fetch_stats(&backend, &ipc)));
                emit(AppEvent::IndexConfigLoaded(fetch_index_config(&backend, &ipc)));

                while !w_shutdown.load(Ordering::SeqCst) {
                    // Periodically check if Windows Service became available while in standalone mode
                    if !force_standalone
                        && matches!(backend, BackendState::Local(_))
                        && last_probe.elapsed() >= Duration::from_secs(10)
                    {
                        last_probe = std::time::Instant::now();
                        if ipc.ping() {
                            info!("SearchFile Windows Service detected — switching to PipeBackend");
                            backend = BackendState::Pipe;
                            emit(AppEvent::StatsUpdated(fetch_stats(&backend, &ipc)));
                            emit(AppEvent::IndexConfigLoaded(fetch_index_config(&backend, &ipc)));
                        }
                    }

                    match cmd_rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(SearchCmd::Query {
                            generation: req_gen,
                            raw,
                            tab_filter,
                        }) => {
                            if req_gen != w_gen.load(Ordering::Relaxed) {
                                continue;
                            }
                            let cfg = w_cfg.read().unwrap().clone();
                            let parsed = parse_query(&raw);
                            let effective_filter = parsed.filter.unwrap_or(tab_filter);
                            let limit = cfg.max_results.max(10);

                            // Stage 1: Instant local providers
                            let mut local_results = Vec::new();
                            if parsed.force_web {
                                if !parsed.text.is_empty() {
                                    local_results.push(make_web_result(&parsed.text, cfg.web_search_engine));
                                }
                                emit(AppEvent::SearchCompleted {
                                    generation: req_gen,
                                    results: local_results,
                                    is_final: true,
                                });
                                continue;
                            }

                            if effective_filter == SearchFilter::All && !parsed.text.is_empty() {
                                if let Some(calc) = calculator::evaluate(&parsed.text) {
                                    local_results.push(calc);
                                }
                            }
                            if effective_filter == SearchFilter::Clipboard {
                                local_results.extend(w_clip.search(&parsed.text, &parsed.folded, limit));
                            } else if !parsed.text.is_empty() {
                                if matches!(effective_filter, SearchFilter::All | SearchFilter::Apps) {
                                    local_results.extend(apps.search(&parsed.text, &parsed.folded, limit));
                                }
                                if matches!(effective_filter, SearchFilter::All | SearchFilter::System) {
                                    local_results.extend(system::search(&parsed.text, &parsed.folded, limit));
                                }
                                if matches!(effective_filter, SearchFilter::All | SearchFilter::Bookmarks) {
                                    local_results.extend(bookmarks.search(&parsed.text, &parsed.folded, limit));
                                }
                                if effective_filter == SearchFilter::All {
                                    local_results.extend(w_clip.search(&parsed.text, &parsed.folded, 8));
                                }
                            } else if effective_filter == SearchFilter::System {
                                local_results.extend(system::search("", "", limit));
                            } else if effective_filter == SearchFilter::Bookmarks {
                                local_results.extend(bookmarks.search("", "", limit));
                            } else if effective_filter == SearchFilter::Apps {
                                local_results.extend(apps.search("", "", limit));
                            }

                            let needs_index = !parsed.text.is_empty()
                                && matches!(
                                    effective_filter,
                                    SearchFilter::All | SearchFilter::Files | SearchFilter::Content
                                );

                            if needs_index && !local_results.is_empty() {
                                let frec = w_frec.read().unwrap().clone();
                                let mut stage1 = local_results.clone();
                                finalize_results(&mut stage1, &frec, &parsed.text, effective_filter, cfg.web_search_engine, limit);
                                emit(AppEvent::SearchCompleted {
                                    generation: req_gen,
                                    results: stage1,
                                    is_final: false,
                                });
                            }

                            if req_gen != w_gen.load(Ordering::Relaxed) {
                                continue;
                            }

                            // Stage 2: File + Content index (via Pipe or Local)
                            if needs_index {
                                let idx_hits = match &backend {
                                    BackendState::Pipe => {
                                        match ipc.send(
                                            &IpcRequest::Search {
                                                query: parsed.text.clone(),
                                                filter: effective_filter,
                                                limit,
                                                user_home: user_home.clone(),
                                            },
                                            300,
                                        ) {
                                            Ok(IpcResponse::SearchResults(r)) => r,
                                            _ => Vec::new(),
                                        }
                                    }
                                    BackendState::Local(core) => {
                                        core.search(&parsed.text, effective_filter, limit, user_home.as_deref())
                                    }
                                };
                                local_results.extend(idx_hits);
                            }

                            if req_gen != w_gen.load(Ordering::Relaxed) {
                                continue;
                            }

                            let frec = w_frec.read().unwrap().clone();
                            finalize_results(&mut local_results, &frec, &parsed.text, effective_filter, cfg.web_search_engine, limit);
                            emit(AppEvent::SearchCompleted {
                                generation: req_gen,
                                results: local_results,
                                is_final: true,
                            });
                        }
                        Ok(SearchCmd::PollStats) => {
                            emit(AppEvent::StatsUpdated(fetch_stats(&backend, &ipc)));
                        }
                        Ok(SearchCmd::LoadIndexConfig) => {
                            emit(AppEvent::IndexConfigLoaded(fetch_index_config(&backend, &ipc)));
                        }
                        Ok(SearchCmd::UpdateIndexConfig(new_cfg)) => {
                            let res = match &backend {
                                BackendState::Pipe => match ipc.send(&IpcRequest::UpdateIndexConfig(new_cfg.clone()), 500) {
                                    Ok(IpcResponse::Ok) => Ok(()),
                                    Ok(IpcResponse::Error(e)) => Err(e),
                                    Err(e) => Err(e),
                                    _ => Err("Phản hồi IPC không hợp lệ".into()),
                                },
                                BackendState::Local(core) => {
                                    core.update_config(new_cfg.clone());
                                    let mut cfg = w_cfg.write().unwrap();
                                    cfg.local_index = new_cfg.clone();
                                    cfg.save()
                                }
                            };
                            match res {
                                Ok(()) => {
                                    emit(AppEvent::IndexConfigLoaded(new_cfg));
                                    emit(AppEvent::Toast {
                                        message: "Đã lưu cấu hình chỉ mục".into(),
                                        is_error: false,
                                    });
                                }
                                Err(e) => emit(AppEvent::Toast {
                                    message: format!("Lỗi lưu cấu hình chỉ mục: {e}"),
                                    is_error: true,
                                }),
                            }
                        }
                        Ok(SearchCmd::TriggerReindexFiles) => {
                            match &backend {
                                BackendState::Pipe => {
                                    let _ = ipc.send(&IpcRequest::TriggerReindexFiles, 300);
                                }
                                BackendState::Local(core) => core.files.trigger_rescan(),
                            }
                            emit(AppEvent::Toast {
                                message: "Đang quét lại toàn bộ chỉ mục file...".into(),
                                is_error: false,
                            });
                        }
                        Ok(SearchCmd::TriggerReindexContent) => {
                            match &backend {
                                BackendState::Pipe => {
                                    let _ = ipc.send(&IpcRequest::TriggerReindexContent, 300);
                                }
                                BackendState::Local(core) => core.content.trigger_rebuild(),
                            }
                            emit(AppEvent::Toast {
                                message: "Đang xây dựng lại chỉ mục nội dung file...".into(),
                                is_error: false,
                            });
                        }
                        Ok(SearchCmd::ReloadUserProviders) => {
                            apps.reload_async();
                            bookmarks.reload();
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }

                if let BackendState::Local(core) = backend {
                    core.stop();
                }
            })
            .expect("Failed to spawn search-engine thread");

        Self {
            cmd_tx,
            generation,
            clipboard,
            frecency,
            app_config,
            egui_ctx,
            shutdown,
        }
    }

    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        *self.egui_ctx.lock().unwrap() = Some(ctx);
    }

    pub fn query(&self, raw: String, tab_filter: SearchFilter) -> u64 {
        let req_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.cmd_tx.send(SearchCmd::Query {
            generation: req_gen,
            raw,
            tab_filter,
        });
        req_gen
    }

    pub fn poll_stats(&self) {
        let _ = self.cmd_tx.send(SearchCmd::PollStats);
    }

    pub fn load_index_config(&self) {
        let _ = self.cmd_tx.send(SearchCmd::LoadIndexConfig);
    }

    pub fn update_index_config(&self, cfg: IndexConfig) {
        let _ = self.cmd_tx.send(SearchCmd::UpdateIndexConfig(cfg));
    }

    pub fn trigger_reindex_files(&self) {
        let _ = self.cmd_tx.send(SearchCmd::TriggerReindexFiles);
    }

    pub fn trigger_reindex_content(&self) {
        let _ = self.cmd_tx.send(SearchCmd::TriggerReindexContent);
    }

    pub fn reload_user_providers(&self) {
        let _ = self.cmd_tx.send(SearchCmd::ReloadUserProviders);
    }

    pub fn update_app_config(&self, cfg: AppConfig) {
        self.clipboard.update_config(cfg.clipboard.clone());
        *self.app_config.write().unwrap() = cfg;
    }

    pub fn record_usage(&self, id: &str) {
        let mut map = self.frecency.write().unwrap();
        let entry = map.entry(id.to_string()).or_insert(UsageRecord {
            count: 0,
            last_used_ts: 0,
        });
        entry.count = entry.count.saturating_add(1);
        entry.last_used_ts = now_unix_secs();
        save_frecency(&map);
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

fn fetch_stats(backend: &BackendState, ipc: &IpcClient) -> IndexStats {
    match backend {
        BackendState::Pipe => match ipc.send(&IpcRequest::GetStats, 200) {
            Ok(IpcResponse::Stats(s)) => s,
            _ => IndexStats {
                backend_mode: BackendMode::Connecting,
                ..Default::default()
            },
        },
        BackendState::Local(core) => core.stats(BackendMode::Standalone),
    }
}

fn fetch_index_config(backend: &BackendState, ipc: &IpcClient) -> IndexConfig {
    match backend {
        BackendState::Pipe => match ipc.send(&IpcRequest::GetIndexConfig, 200) {
            Ok(IpcResponse::IndexConfig(c)) => c,
            _ => IndexConfig::default_for_service(),
        },
        BackendState::Local(core) => core.config.read().unwrap().clone(),
    }
}

fn finalize_results(
    results: &mut Vec<SearchResult>,
    frecency: &FrecencyMap,
    query_text: &str,
    filter: SearchFilter,
    engine: crate::config::SearchEngineKind,
    limit: usize,
) {
    // Apply frecency boost and deduplicate by target+kind
    let mut seen = std::collections::HashSet::new();
    results.retain(|r| seen.insert((r.kind, r.target.to_ascii_lowercase())));
    for r in results.iter_mut() {
        r.score += frecency_boost(frecency, &r.id);
    }
    results.sort_by(|a, b| b.score.cmp(&a.score));
    results.truncate(limit);

    // Direct URL open if input looks like a URL
    let trimmed = query_text.trim();
    if filter == SearchFilter::All && looks_like_url(trimmed) {
        let url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        };
        results.insert(
            0,
            SearchResult {
                id: format!("url:{url}"),
                kind: ItemKind::Bookmark,
                title: format!("Mở URL: {trimmed}"),
                subtitle: url.clone(),
                target: url,
                snippet: None,
                score: 500_000,
                size_bytes: None,
                modified_ts: None,
                is_uwp: false,
                requires_confirm: false,
            },
        );
    }

    // Always append web search fallback at bottom when query is non-empty in All filter
    if filter == SearchFilter::All && !trimmed.is_empty() {
        results.push(make_web_result(trimmed, engine));
    }
}

fn make_web_result(query: &str, engine: crate::config::SearchEngineKind) -> SearchResult {
    let url = engine.build_url(query);
    SearchResult {
        id: format!("web:{query}"),
        kind: ItemKind::WebSearch,
        title: format!("Tìm \"{query}\" trên {}", engine.label()),
        subtitle: url.clone(),
        target: url,
        snippet: None,
        score: ItemKind::WebSearch.priority_boost(),
        size_bytes: None,
        modified_ts: None,
        is_uwp: false,
        requires_confirm: false,
    }
}

fn looks_like_url(s: &str) -> bool {
    if s.contains(' ') {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return true;
    }
    if lower.contains('\\') || lower.contains(':') {
        return false;
    }
    let tlds = [".com", ".vn", ".org", ".net", ".io", ".dev", ".app", ".gov", ".edu", ".ai"];
    tlds.iter().any(|t| lower.ends_with(t) && lower.len() > t.len() + 1)
}
