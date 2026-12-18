use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    ReleaseDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON};

use crate::model::{ItemKind, SearchResult};
use crate::platform::to_wide;

const ICON_SIZE: i32 = 32;

struct IconRequest {
    key: String,
    target: String,
    is_uwp: bool,
    is_dir: bool,
    ext_only: Option<String>,
}

struct IconResponse {
    key: String,
    rgba: Option<(Vec<u8>, usize, usize)>,
}

pub struct IconCache {
    textures: HashMap<String, Option<TextureHandle>>,
    pending: HashSet<String>,
    req_tx: Sender<IconRequest>,
    res_rx: Receiver<IconResponse>,
}

impl IconCache {
    pub fn new(ctx: egui::Context) -> Self {
        let (req_tx, req_rx) = unbounded::<IconRequest>();
        let (res_tx, res_rx) = unbounded::<IconResponse>();
        let ctx_arc = Arc::new(Mutex::new(ctx));

        std::thread::Builder::new()
            .name("icon-loader".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                while let Ok(req) = req_rx.recv() {
                    let rgba = extract_icon(&req);
                    let _ = res_tx.send(IconResponse {
                        key: req.key,
                        rgba,
                    });
                    if let Ok(c) = ctx_arc.lock() {
                        c.request_repaint();
                    }
                }
                CoUninitialize();
            })
            .ok();

        Self {
            textures: HashMap::new(),
            pending: HashSet::new(),
            req_tx,
            res_rx,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(resp) = self.res_rx.try_recv() {
            self.pending.remove(&resp.key);
            let handle = resp.rgba.map(|(pixels, w, h)| {
                let is_premul = pixels
                    .chunks_exact(4)
                    .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
                let img = if is_premul {
                    ColorImage::from_rgba_premultiplied([w, h], &pixels)
                } else {
                    ColorImage::from_rgba_unmultiplied([w, h], &pixels)
                };
                ctx.load_texture(format!("ico:{}", resp.key), img, TextureOptions::LINEAR)
            });
            self.textures.insert(resp.key, handle);
        }
    }

    pub fn get_or_request(&mut self, item: &SearchResult) -> Option<TextureId> {
        let req = match item.kind {
            ItemKind::App => IconRequest {
                key: format!("app:{}", item.target.to_ascii_lowercase()),
                target: item.target.clone(),
                is_uwp: item.is_uwp,
                is_dir: false,
                ext_only: None,
            },
            ItemKind::Folder => IconRequest {
                key: "dir:generic".into(),
                target: item.target.clone(),
                is_uwp: false,
                is_dir: true,
                ext_only: None,
            },
            ItemKind::File | ItemKind::ContentMatch => {
                let ext = Path::new(&item.target)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "exe" | "lnk" | "ico" | "msi" | "cur" | "scr" | "appref-ms" | "url"
                ) {
                    IconRequest {
                        key: format!("file:{}", item.target.to_ascii_lowercase()),
                        target: item.target.clone(),
                        is_uwp: false,
                        is_dir: false,
                        ext_only: None,
                    }
                } else if !ext.is_empty() {
                    IconRequest {
                        key: format!("ext:{ext}"),
                        target: item.target.clone(),
                        is_uwp: false,
                        is_dir: false,
                        ext_only: Some(format!("dummy.{ext}")),
                    }
                } else {
                    IconRequest {
                        key: "file:generic".into(),
                        target: item.target.clone(),
                        is_uwp: false,
                        is_dir: false,
                        ext_only: Some("dummy".into()),
                    }
                }
            }
            _ => return None,
        };

        if let Some(cached) = self.textures.get(&req.key) {
            return cached.as_ref().map(|h| h.id());
        }
        if self.pending.insert(req.key.clone()) {
            let _ = self.req_tx.send(req);
        }
        None
    }
}

unsafe fn extract_icon(req: &IconRequest) -> Option<(Vec<u8>, usize, usize)> {
    // 1. Generic folder or file extension lookup via SHGetFileInfoW (instant, no disk hit)
    if req.is_dir {
        if let Some(px) = unsafe { shgetfileinfo_rgba("folder", FILE_ATTRIBUTE_DIRECTORY.0, true) } {
            return Some(px);
        }
    }
    if let Some(dummy) = &req.ext_only {
        if let Some(px) = unsafe { shgetfileinfo_rgba(dummy, FILE_ATTRIBUTE_NORMAL.0, true) } {
            return Some(px);
        }
    }

    // 2. Shell item image factory (works for UWP/Store apps via shell:AppsFolder\..., .lnk, .exe, files)
    let parse_name = if req.is_uwp {
        format!("shell:AppsFolder\\{}", req.target)
    } else {
        req.target.clone()
    };
    if let Some(px) = unsafe { shell_item_image_rgba(&parse_name, ICON_SIZE) } {
        return Some(px);
    }

    // 3. Fallback to SHGetFileInfoW on real path
    if !req.is_uwp {
        return unsafe { shgetfileinfo_rgba(&req.target, 0, false) };
    }
    None
}

unsafe fn shell_item_image_rgba(parsing_name: &str, size: i32) -> Option<(Vec<u8>, usize, usize)> {
    let wide = to_wide(parsing_name);
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    let hbmp = unsafe {
        factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY)
    }
    .ok()?;
    let res = unsafe { hbitmap_to_rgba(hbmp) };
    unsafe {
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
    }
    res
}

unsafe fn shgetfileinfo_rgba(
    path: &str,
    file_attrs: u32,
    use_attrs: bool,
) -> Option<(Vec<u8>, usize, usize)> {
    let wide = to_wide(path);
    let mut shfi = SHFILEINFOW::default();
    let mut flags = SHGFI_ICON | SHGFI_LARGEICON;
    if use_attrs {
        flags |= SHGFI_USEFILEATTRIBUTES;
    }
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(file_attrs),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok == 0 || shfi.hIcon.is_invalid() {
        return None;
    }
    let res = unsafe { hicon_to_rgba(shfi.hIcon, ICON_SIZE) };
    unsafe {
        let _ = DestroyIcon(shfi.hIcon);
    }
    res
}

unsafe fn hicon_to_rgba(hicon: HICON, size: i32) -> Option<(Vec<u8>, usize, usize)> {
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let hbmp = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let old = SelectObject(mem_dc, HGDIOBJ(hbmp.0));

        let byte_len = (size * size * 4) as usize;
        std::ptr::write_bytes(bits as *mut u8, 0, byte_len);
        let drawn = DrawIconEx(mem_dc, 0, 0, hicon, size, size, 0, None, DI_NORMAL).is_ok();

        let out = if drawn && !bits.is_null() {
            let slice = std::slice::from_raw_parts(bits as *const u8, byte_len);
            Some(bgra_to_rgba(slice, size as usize, size as usize))
        } else {
            None
        };

        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        out
    }
}

unsafe fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<(Vec<u8>, usize, usize)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        ) == 0
        {
            return None;
        }
        let w = bm.bmWidth.max(1);
        let h = bm.bmHeight.abs().max(1);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let screen_dc = GetDC(None);
        let lines = GetDIBits(
            screen_dc,
            hbmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen_dc);
        if lines == 0 {
            return None;
        }
        Some(bgra_to_rgba(&buf, w as usize, h as usize))
    }
}

fn bgra_to_rgba(src: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let mut out = vec![0u8; src.len()];
    let mut any_alpha = false;
    for (dst_px, src_px) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        dst_px[0] = src_px[2]; // R
        dst_px[1] = src_px[1]; // G
        dst_px[2] = src_px[0]; // B
        dst_px[3] = src_px[3]; // A
        if src_px[3] != 0 {
            any_alpha = true;
        }
    }
    if !any_alpha {
        for px in out.chunks_exact_mut(4) {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    }
    (out, w, h)
}
