use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use windows::core::{PCWSTR, w};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, FlushFileBuffers, OPEN_EXISTING,
    ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;

use crate::config::IndexConfig;
use crate::model::{IndexStats, SearchFilter, SearchResult};

pub const PIPE_NAME_STR: &str = r"\\.\pipe\SearchFileSvc";
pub const PIPE_NAME_W: PCWSTR = w!(r"\\.\pipe\SearchFileSvc");
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024; // 16 MB

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum IpcRequest {
    Ping,
    Search {
        query: String,
        filter: SearchFilter,
        limit: usize,
        user_home: Option<String>,
    },
    GetStats,
    GetIndexConfig,
    UpdateIndexConfig(IndexConfig),
    TriggerReindexFiles,
    TriggerReindexContent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcResponse {
    Pong { version: String },
    SearchResults(Vec<SearchResult>),
    Stats(IndexStats),
    IndexConfig(IndexConfig),
    Ok,
    Error(String),
}

/// Write a length-prefixed UTF-8 JSON frame.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|e| format!("IPC serialize error: {e}"))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(format!("IPC frame too large: {} bytes", payload.len()));
    }
    let len = payload.len() as u32;
    writer
        .write_all(&len.to_le_bytes())
        .map_err(|e| format!("IPC write len error: {e}"))?;
    writer
        .write_all(&payload)
        .map_err(|e| format!("IPC write payload error: {e}"))?;
    writer.flush().map_err(|e| format!("IPC flush error: {e}"))?;
    Ok(())
}

/// Read a length-prefixed UTF-8 JSON frame.
pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> Result<T, String> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .map_err(|e| format!("IPC read len error: {e}"))?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(format!("IPC invalid frame size: {len} bytes"));
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("IPC read payload error: {e}"))?;
    serde_json::from_slice(&payload).map_err(|e| format!("IPC deserialize error: {e}"))
}

/// Thin `Read`/`Write` adapter around a Win32 pipe `HANDLE`.
pub struct PipeStream {
    handle: HANDLE,
}

unsafe impl Send for PipeStream {}

impl PipeStream {
    pub fn from_handle(handle: HANDLE) -> Self {
        Self { handle }
    }

    pub fn raw_handle(&self) -> HANDLE {
        self.handle
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut read_bytes = 0u32;
        unsafe {
            ReadFile(self.handle, Some(buf), Some(&mut read_bytes), None)
                .map_err(|e| std::io::Error::from_raw_os_error(e.code().0))?;
        }
        Ok(read_bytes as usize)
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut written = 0u32;
        unsafe {
            WriteFile(self.handle, Some(buf), Some(&mut written), None)
                .map_err(|e| std::io::Error::from_raw_os_error(e.code().0))?;
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        unsafe {
            let _ = FlushFileBuffers(self.handle);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct IpcClient;

impl IpcClient {
    pub fn send(&self, req: &IpcRequest, wait_ms: u32) -> Result<IpcResponse, String> {
        let mut stream = Self::connect(wait_ms)?;
        write_frame(&mut stream, req)?;
        read_frame(&mut stream)
    }

    pub fn ping(&self) -> bool {
        matches!(self.send(&IpcRequest::Ping, 120), Ok(IpcResponse::Pong { .. }))
    }

    fn connect(wait_ms: u32) -> Result<PipeStream, String> {
        for attempt in 0..3 {
            let res = unsafe {
                CreateFileW(
                    PIPE_NAME_W,
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            };
            match res {
                Ok(handle) if !handle.is_invalid() => return Ok(PipeStream::from_handle(handle)),
                Ok(_) => return Err("Invalid pipe handle".into()),
                Err(e) => {
                    let win32_err = (e.code().0 as u32) & 0xFFFF;
                    if win32_err == ERROR_PIPE_BUSY.0 && attempt < 2 {
                        let ok = unsafe { WaitNamedPipeW(PIPE_NAME_W, wait_ms) }.as_bool();
                        if ok {
                            continue;
                        }
                    }
                    return Err(format!("Cannot connect to {}: {e}", PIPE_NAME_STR));
                }
            }
        }
        Err("Pipe busy timeout".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_unicode() {
        let req = IpcRequest::Search {
            query: "báo cáo tài chính ĐẶC BIỆT".into(),
            filter: SearchFilter::Content,
            limit: 40,
            user_home: Some(r"C:\Users\Hieudx2".into()),
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();
        let decoded: IpcRequest = read_frame(&mut Cursor::new(buf)).unwrap();
        assert_eq!(req, decoded);
    }

    #[test]
    fn frame_rejects_oversized_and_zero() {
        let zero = 0u32.to_le_bytes().to_vec();
        assert!(read_frame::<_, IpcRequest>(&mut Cursor::new(zero)).is_err());

        let huge = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes().to_vec();
        assert!(read_frame::<_, IpcRequest>(&mut Cursor::new(huge)).is_err());
    }
}
