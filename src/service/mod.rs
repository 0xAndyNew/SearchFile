use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tracing::{error, info, warn};
use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

use crate::config::{IndexConfig, service_config_path, service_data_dir};
use crate::ipc::{IpcClient, IpcRequest, IpcResponse, PIPE_NAME_W, PipeStream, read_frame, write_frame};
use crate::model::{APP_VERSION, BackendMode, IndexStats, SearchFilter};
use crate::providers::content::ContentIndex;
use crate::providers::files::FileIndex;
use crate::search::normalize::fold_vietnamese;

pub const SERVICE_NAME: &str = "SearchFile";
pub const SERVICE_DISPLAY_NAME: &str = "SearchFile Indexing Service";
pub const SERVICE_DESCRIPTION: &str =
    "Dịch vụ lập chỉ mục file và nội dung thời gian thực cho SearchFile.";

/// Local-only SDDL: SYSTEM & Administrators full access, Authenticated Users read/write.
const PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)";

define_windows_service!(ffi_service_main, service_main);

pub fn run_service() -> Result<(), String> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
        .map_err(|e| format!("Failed to start Windows service dispatcher: {e}"))
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = run_service_inner() {
        error!("SearchFile service exited with error: {e}");
    }
}

fn run_service_inner() -> Result<(), String> {
    let data_dir = service_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_for_handler = shutdown.clone();

    let status_handle = service_control_handler::register(SERVICE_NAME, move |control_event| {
        match control_event {
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            ServiceControl::Stop | ServiceControl::Shutdown => {
                info!("Received service stop/shutdown signal");
                shutdown_for_handler.store(true, Ordering::SeqCst);
                // Poke the blocking ConnectNamedPipe so the accept loop exits immediately
                let _ = IpcClient.ping();
                ServiceControlHandlerResult::NoError
            }
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    })
    .map_err(|e| format!("Failed to register service control handler: {e}"))?;

    let set_state = |state: ServiceState, exit_code: u32, wait_hint_ms: u64| {
        let controls = if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        };
        let status = ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: controls,
            exit_code: ServiceExitCode::Win32(exit_code),
            checkpoint: 0,
            wait_hint: Duration::from_millis(wait_hint_ms),
            process_id: None,
        };
        if let Err(e) = status_handle.set_service_status(status) {
            warn!("set_service_status({state:?}) failed: {e}");
        }
    };

    set_state(ServiceState::StartPending, 0, 5_000);

    let cfg_path = service_config_path();
    let index_cfg = IndexConfig::load_from(&cfg_path, true);
    if !cfg_path.exists() {
        let _ = index_cfg.save_to(&cfg_path);
    }

    let core = Arc::new(IndexingCore::new(data_dir.clone(), index_cfg, shutdown.clone()));
    core.start();

    set_state(ServiceState::Running, 0, 0);
    info!("SearchFile service is running (data dir: {})", data_dir.display());

    // Blocking accept loop for Named Pipe IPC
    run_pipe_server(core.clone(), cfg_path, shutdown.clone());

    set_state(ServiceState::StopPending, 0, 5_000);
    core.stop();
    set_state(ServiceState::Stopped, 0, 0);
    info!("SearchFile service stopped cleanly");
    Ok(())
}

/// Shared indexing engine used by both the Windows Service (`--service`) and `LocalBackend` (`--standalone`).
pub struct IndexingCore {
    pub files: Arc<FileIndex>,
    pub content: Arc<ContentIndex>,
    pub config: std::sync::RwLock<IndexConfig>,
}

impl IndexingCore {
    pub fn new(data_dir: PathBuf, config: IndexConfig, shutdown: Arc<AtomicBool>) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let content = Arc::new(ContentIndex::new(
            data_dir.join("content_index"),
            config.clone(),
            shutdown.clone(),
        ));
        let files = Arc::new(FileIndex::new(
            data_dir.join("file_index.bin"),
            config.clone(),
            Some(content.clone()),
            shutdown,
        ));
        Self {
            files,
            content,
            config: std::sync::RwLock::new(config),
        }
    }

    pub fn start(&self) {
        self.files.start();
        self.content.start();
    }

    pub fn stop(&self) {
        self.files.save_cache();
        self.content.flush();
    }

    pub fn update_config(&self, new_cfg: IndexConfig) {
        let old_cfg = self.config.read().unwrap().clone();
        *self.config.write().unwrap() = new_cfg.clone();
        let files_changed = old_cfg.index_roots != new_cfg.index_roots
            || old_cfg.excluded_dirs != new_cfg.excluded_dirs;
        let content_changed = old_cfg.content_enabled != new_cfg.content_enabled
            || old_cfg.content_roots != new_cfg.content_roots
            || old_cfg.content_excluded_dirs != new_cfg.content_excluded_dirs
            || old_cfg.max_file_mb != new_cfg.max_file_mb
            || old_cfg.content_extensions != new_cfg.content_extensions;
        self.files.update_config(new_cfg.clone(), files_changed);
        self.content.update_config(new_cfg, content_changed);
    }

    pub fn stats(&self, mode: BackendMode) -> IndexStats {
        let (file_count, folder_count, is_scanning_files, file_err) = self.files.stats();
        let (content_doc_count, is_indexing_content, content_err) = self.content.stats();
        IndexStats {
            file_count,
            folder_count,
            content_doc_count,
            is_scanning_files,
            is_indexing_content,
            backend_mode: mode,
            last_error: file_err.or(content_err),
        }
    }

    pub fn search(
        &self,
        query: &str,
        filter: SearchFilter,
        limit: usize,
        user_home: Option<&str>,
    ) -> Vec<crate::model::SearchResult> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let folded = fold_vietnamese(trimmed);
        let mut results = Vec::new();

        if matches!(filter, SearchFilter::All | SearchFilter::Files) {
            let file_hits = self.files.search(trimmed, &folded, limit, user_home);
            results.extend(file_hits);
        }

        if matches!(filter, SearchFilter::All | SearchFilter::Content) {
            let min_len = if filter == SearchFilter::Content { 1 } else { 2 };
            if folded.chars().count() >= min_len {
                let content_limit = if filter == SearchFilter::Content {
                    limit
                } else {
                    limit.min(20)
                };
                let content_hits = self.content.search(trimmed, &folded, content_limit, user_home);
                results.extend(content_hits);
            }
        }

        results
    }
}

/// Prevent leaking file paths belonging to another Windows user account when running as `LocalSystem`.
pub fn is_visible_to_user(path: &str, user_home: Option<&str>) -> bool {
    let Some(home) = user_home else {
        return true;
    };
    let path_lower = path.to_ascii_lowercase();
    let users_prefix = r"c:\users\";
    if !path_lower.starts_with(users_prefix) {
        return true;
    }
    let home_lower = home.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    if path_lower == home_lower || path_lower.starts_with(&format!("{home_lower}\\")) {
        return true;
    }
    if path_lower == r"c:\users\public" || path_lower.starts_with(r"c:\users\public\") {
        return true;
    }
    if path_lower == r"c:\users\default" || path_lower.starts_with(r"c:\users\default\") {
        return true;
    }
    false
}

fn create_pipe_instance() -> Result<HANDLE, String> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let sddl_wide: Vec<u16> = PIPE_SDDL.encode_utf16().chain(std::iter::once(0)).collect();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows::core::PCWSTR(sddl_wide.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    };
    if let Err(e) = ok {
        return Err(format!("ConvertStringSecurityDescriptor failed: {e}"));
    }

    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };

    let handle = unsafe {
        CreateNamedPipeW(
            PIPE_NAME_W,
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            Some(&sa),
        )
    };

    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }

    if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "CreateNamedPipeW failed: {}",
            windows::core::Error::from_thread()
        ));
    }
    Ok(handle)
}

fn run_pipe_server(core: Arc<IndexingCore>, cfg_path: PathBuf, shutdown: Arc<AtomicBool>) {
    let _ = w!(""); // keep macro import clean if needed
    while !shutdown.load(Ordering::SeqCst) {
        let handle = match create_pipe_instance() {
            Ok(h) => h,
            Err(e) => {
                error!("{e}");
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };

        let connected = unsafe { ConnectNamedPipe(handle, None) };
        let is_connected = match connected {
            Ok(()) => true,
            Err(e) => ((e.code().0 as u32) & 0xFFFF) == ERROR_PIPE_CONNECTED.0,
        };

        if !is_connected || shutdown.load(Ordering::SeqCst) {
            unsafe {
                let _ = DisconnectNamedPipe(handle);
                let _ = CloseHandle(handle);
            }
            continue;
        }

        let core_clone = core.clone();
        let cfg_path_clone = cfg_path.clone();
        let stream = PipeStream::from_handle(handle);
        std::thread::spawn(move || {
            handle_client(stream, core_clone, cfg_path_clone);
        });
    }
}

fn handle_client(mut stream: PipeStream, core: Arc<IndexingCore>, cfg_path: PathBuf) {
    let response = match read_frame::<_, IpcRequest>(&mut stream) {
        Ok(req) => match req {
            IpcRequest::Ping => IpcResponse::Pong {
                version: APP_VERSION.to_string(),
            },
            IpcRequest::Search {
                query,
                filter,
                limit,
                user_home,
            } => IpcResponse::SearchResults(core.search(&query, filter, limit, user_home.as_deref())),
            IpcRequest::GetStats => IpcResponse::Stats(core.stats(BackendMode::Service)),
            IpcRequest::GetIndexConfig => {
                IpcResponse::IndexConfig(core.config.read().unwrap().clone())
            }
            IpcRequest::UpdateIndexConfig(new_cfg) => {
                if let Err(e) = new_cfg.save_to(&cfg_path) {
                    IpcResponse::Error(format!("Không lưu được cấu hình service: {e}"))
                } else {
                    core.update_config(new_cfg);
                    IpcResponse::Ok
                }
            }
            IpcRequest::TriggerReindexFiles => {
                core.files.trigger_rescan();
                IpcResponse::Ok
            }
            IpcRequest::TriggerReindexContent => {
                core.content.trigger_rebuild();
                IpcResponse::Ok
            }
        },
        Err(e) => IpcResponse::Error(e),
    };

    let _ = write_frame(&mut stream, &response);
    unsafe {
        let _ = DisconnectNamedPipe(stream.raw_handle());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_visibility_filter() {
        let home = Some(r"C:\Users\Hieudx2");
        assert!(is_visible_to_user(r"D:\Projects\main.rs", home));
        assert!(is_visible_to_user(r"C:\Windows\notepad.exe", home));
        assert!(is_visible_to_user(r"C:\Users\Hieudx2\Documents\a.docx", home));
        assert!(is_visible_to_user(r"c:\users\hieudx2\desktop\b.txt", home));
        assert!(is_visible_to_user(r"C:\Users\Public\Desktop\app.lnk", home));
        assert!(!is_visible_to_user(r"C:\Users\OtherUser\Documents\secret.pdf", home));
        assert!(!is_visible_to_user(r"C:\Users\Hieudx2Other\a.txt", home));
        assert!(is_visible_to_user(r"C:\Users\OtherUser\a.txt", None));
    }
}
