//! Dropped images attached to an agent's prompt the way the agent pastes
//! them itself — the image on the clipboard, then its paste-image key — so a
//! drop lands as an attachment (Claude Code's `[Image #1]`) rather than a
//! path, as the macOS app's `AgentImagePaste` does.
//!
//! macOS only. Claude Code, Codex and OpenCode take a clipboard PNG on
//! ctrl+v there (Claude Code reads it through `osascript … «class PNGf»`,
//! which GPUI's `public.png` write satisfies). GPUI's X11 and Wayland
//! clipboards write text only, and on Windows it writes the registered
//! "PNG" format but no CF_DIB, which Claude Code's PowerShell read does not
//! see: there, and for every other agent and every non-image, paths are
//! typed as before.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Maximum pasted image size accepted locally (matches macOS `PasteMedia.maxBytes`).
pub const MAX_PASTE_BYTES: usize = 20 * 1024 * 1024;

static PASTE_SEQ: AtomicU64 = AtomicU64::new(1);

/// How long the agent gets to read the clipboard before the next image
/// replaces it. Claude Code shells out to osascript for every paste.
pub const PASTE_INTERVAL: Duration = Duration::from_millis(800);
/// After the last image, before the user's clipboard comes back.
pub const RESTORE_AFTER: Duration = Duration::from_millis(1500);

/// The paste-image key, as typed: ctrl+v.
pub const PASTE_KEY: &str = "ctrl-v";

/// Whether drops on a pane running `agent` (seahelm-core's agent type) are
/// attached rather than typed. The macOS app's set; Cursor Agent attaches
/// from a typed path instead.
pub fn supports(agent: &str) -> bool {
    crate::platform::MAC && matches!(agent, "claudeCode" | "codex" | "opencode")
}

/// An image by its extension; PDFs and other documents are not.
pub fn is_image(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif")
}

const PNG_SIGNATURE: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// PNG bytes for an image file: the file itself when it is a PNG, else
/// re-encoded with its EXIF orientation applied. HEIC, which the `image`
/// crate does not read, goes through macOS's `sips`. None when it cannot be
/// decoded.
pub fn png_for(path: &Path) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok().filter(|d| !d.is_empty())?;
    if data.starts_with(PNG_SIGNATURE) {
        return Some(data);
    }
    reencode(&data).or_else(|| sips(path))
}

fn reencode(data: &[u8]) -> Option<Vec<u8>> {
    use image::ImageDecoder;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

fn sips(path: &Path) -> Option<Vec<u8>> {
    if !crate::platform::MAC {
        return None;
    }
    let out = std::env::temp_dir().join(format!("seahelm-drop-{}-{:x}.png", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos()));
    let ok = std::process::Command::new("sips")
        .args(["-s", "format", "png"])
        .arg(path)
        .arg("--out")
        .arg(&out)
        .output()
        .is_ok_and(|o| o.status.success());
    let png = ok.then(|| std::fs::read(&out).ok()).flatten();
    let _ = std::fs::remove_file(&out);
    png.filter(|p| p.starts_with(PNG_SIGNATURE))
}

/// PNG bytes for in-memory image bytes (PNG passed through, other formats
/// decoded and re-encoded as PNG with EXIF orientation applied).
pub fn png_from_bytes(data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() > MAX_PASTE_BYTES {
        return None;
    }
    if data.starts_with(PNG_SIGNATURE) {
        return Some(data.to_vec());
    }
    reencode(data)
}

/// Convert a Windows `CF_DIB` / `CF_DIBV5` memory block into PNG bytes by
/// prepending a 14-byte `BITMAPFILEHEADER` and decoding via the `image` crate.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 || dib.len() > MAX_PASTE_BYTES {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?) as usize;
    // BI_BITFIELDS (3) stores 3 DWORD channel masks after a 40-byte BITMAPINFOHEADER;
    // V4 (108) and V5 (124) headers already include the masks inside `header_size`.
    let table_bytes = if clr_used > 0 {
        clr_used.saturating_mul(4)
    } else if bit_count <= 8 {
        (1usize << bit_count).saturating_mul(4)
    } else if header_size == 40 && compression == 3 {
        12
    } else {
        0
    };
    let pixel_offset = 14usize.checked_add(header_size)?.checked_add(table_bytes)?;
    let file_size = 14usize.checked_add(dib.len())?;
    if pixel_offset > file_size {
        return None;
    }

    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
    bmp.extend_from_slice(dib);

    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// Read image(s) from the system clipboard as PNG bytes, if the clipboard
/// currently holds an image or copied image file(s). Returns `None` for normal
/// text so callers can fall through to standard text paste.
pub fn clipboard_images(cx: &gpui::App) -> Option<Vec<Vec<u8>>> {
    let item = cx.read_from_clipboard();
    if let Some(item) = &item {
        let mut imgs = Vec::new();
        for entry in item.entries() {
            if let gpui::ClipboardEntry::Image(img) = entry {
                if let Some(png) = png_from_bytes(img.bytes()) {
                    imgs.push(png);
                }
            }
        }
        if !imgs.is_empty() {
            return Some(imgs);
        }
    }

    #[cfg(windows)]
    {
        if let Some(imgs) = windows_clipboard_images() {
            return Some(imgs);
        }
    }

    // Fallback: clipboard holds a path to a local image file.
    if let Some(text) = item.and_then(|i| i.text()) {
        let trimmed = text.trim().trim_matches('"');
        if !trimmed.is_empty() && !trimmed.contains('\n') && !trimmed.contains('\r') {
            let p = Path::new(trimmed);
            if is_image(p) && p.is_file() {
                if let Some(png) = png_for(p) {
                    return Some(vec![png]);
                }
            }
        }
    }

    None
}

#[cfg(windows)]
fn windows_clipboard_images() -> Option<Vec<Vec<u8>>> {
    const CF_DIB: u32 = 8;
    const CF_HDROP: u32 = 15;
    const CF_DIBV5: u32 = 17;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(hwnd: *mut std::ffi::c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn GetClipboardData(format: u32) -> *mut std::ffi::c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(hmem: *mut std::ffi::c_void) -> *const u8;
        fn GlobalUnlock(hmem: *mut std::ffi::c_void) -> i32;
        fn GlobalSize(hmem: *mut std::ffi::c_void) -> usize;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(hdrop: *mut std::ffi::c_void, file_idx: u32, file_buf: *mut u16, cch: u32) -> u32;
    }

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let result = (|| {
            // 1. Explorer-copied image file(s) (`CF_HDROP`).
            if IsClipboardFormatAvailable(CF_HDROP) != 0 {
                let hdrop = GetClipboardData(CF_HDROP);
                if !hdrop.is_null() {
                    let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
                    if count > 0 {
                        let mut paths = Vec::with_capacity(count as usize);
                        for i in 0..count {
                            let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                            if len == 0 {
                                continue;
                            }
                            let mut buf = vec![0u16; len as usize + 1];
                            let got = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
                            if got > 0 {
                                paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..got as usize])));
                            }
                        }
                        if !paths.is_empty() && paths.iter().all(|p| is_image(p) && p.is_file()) {
                            let pngs: Vec<Vec<u8>> = paths.iter().filter_map(|p| png_for(p)).collect();
                            if !pngs.is_empty() {
                                return Some(pngs);
                            }
                        }
                    }
                }
            }

            // 2. Bitmap screenshots (`CF_DIB`, then `CF_DIBV5`).
            for fmt in [CF_DIB, CF_DIBV5] {
                if IsClipboardFormatAvailable(fmt) == 0 {
                    continue;
                }
                let hmem = GetClipboardData(fmt);
                if hmem.is_null() {
                    continue;
                }
                let size = GlobalSize(hmem);
                if size < 40 || size > MAX_PASTE_BYTES {
                    continue;
                }
                let ptr = GlobalLock(hmem);
                if ptr.is_null() {
                    continue;
                }
                let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                GlobalUnlock(hmem);
                if let Some(png) = dib_to_png(&bytes) {
                    return Some(vec![png]);
                }
            }

            None
        })();
        CloseClipboard();
        result
    }
}

/// Persistent cache directory for pasted images (`PasteMediaStore.defaultRoot`
/// on macOS; `%LOCALAPPDATA%\seahelm\paste-media` on Windows; `~/.cache/seahelm/paste-media` on Linux).
pub fn paste_media_root() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        crate::platform::home().join("Library/Caches/seahelm/paste-media")
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("seahelm")
            .join("paste-media")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::platform::home().join(".cache"))
            .join("seahelm/paste-media")
    }
}

/// Save PNG bytes under a unique folder in `paste_media_root()` so the path
/// stays valid until the agent opens it.
pub fn save_pasted_png(png: &[u8]) -> Result<PathBuf, String> {
    if png.is_empty() {
        return Err("Empty image.".into());
    }
    if png.len() > MAX_PASTE_BYTES {
        return Err("Image is larger than 20 MB.".into());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = PASTE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = paste_media_root().join(format!("{}-{}-{seq}", std::process::id(), nanos));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create paste cache dir: {e}"))?;
    let path = dir.join("image.png");
    std::fs::write(&path, png).map_err(|e| format!("Could not write pasted image: {e}"))?;
    Ok(path)
}

/// Compose the task text handed to `worktree.create`: caption first, then
/// pasted image paths on their own line (matching macOS `PasteMedia.composeOrderText`).
pub fn compose_task_with_images(caption: &str, paths: &[PathBuf]) -> String {
    let note = caption.trim();
    let path_line = paths
        .iter()
        .map(|p| format_order_path(p))
        .collect::<Vec<_>>()
        .join(" ");
    match (note.is_empty(), path_line.is_empty()) {
        (true, true) => String::new(),
        (false, true) => note.to_string(),
        (true, false) => path_line,
        (false, false) => format!("{note}\n{path_line}"),
    }
}

fn format_order_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        if s.chars().any(char::is_whitespace) {
            format!("\"{s}\"")
        } else {
            s.into_owned()
        }
    } else {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if matches!(c, ' ' | '\t' | '\\' | '\'' | '"' | '(' | ')' | '[' | ']' | '&' | ';' | '$' | '!' | '*' | '?') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }
}

/// The drop, split: PNGs to attach, in order, and the files that follow as
/// paths (non-images, undecodable images). Reads files: off the UI thread.
pub fn split(paths: &[PathBuf]) -> (Vec<Vec<u8>>, Vec<PathBuf>) {
    let mut images = Vec::new();
    let mut rest = Vec::new();
    for p in paths {
        match is_image(p).then(|| png_for(p)).flatten() {
            Some(png) => images.push(png),
            None => rest.push(p.clone()),
        }
    }
    (images, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_by_extension() {
        assert!(is_image(Path::new("/a/shot.PNG")));
        assert!(is_image(Path::new("/a/photo.heic")));
        assert!(!is_image(Path::new("/a/doc.pdf")));
        assert!(!is_image(Path::new("/a/noext")));
    }

    #[test]
    fn only_agents_that_paste_images_take_them() {
        assert_eq!(supports("claudeCode"), crate::platform::MAC);
        assert!(!supports("cursor"));
        assert!(!supports(""));
    }

    #[test]
    fn a_drop_splits_into_pngs_and_paths() {
        let dir = std::env::temp_dir().join(format!("gpui-image-paste-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A 2×1 JPEG, made here, comes back as a PNG; a PNG as itself.
        let jpeg = dir.join("a.jpg");
        image::RgbImage::from_pixel(2, 1, image::Rgb([200, 10, 10])).save(&jpeg).unwrap();
        let png = dir.join("b.png");
        image::RgbImage::from_pixel(1, 1, image::Rgb([0, 0, 0])).save(&png).unwrap();
        let broken = dir.join("c.png");
        std::fs::write(&broken, b"not an image").unwrap();
        let pdf = dir.join("d.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let (images, rest) = split(&[jpeg, png.clone(), broken.clone(), pdf.clone()]);
        assert_eq!(images.len(), 2);
        assert!(images.iter().all(|i| i.starts_with(PNG_SIGNATURE)));
        assert_eq!(images[1], std::fs::read(&png).unwrap());
        assert_eq!(image::load_from_memory(&images[0]).unwrap().width(), 2);
        assert_eq!(rest, vec![broken, pdf]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dib_converts_to_valid_png() {
        // Minimal 2x1 32-bit BI_RGB BITMAPINFOHEADER + 2 BGRA pixels.
        let mut dib = vec![0u8; 40 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes()); // biSize
        dib[4..8].copy_from_slice(&2i32.to_le_bytes()); // biWidth
        dib[8..12].copy_from_slice(&1i32.to_le_bytes()); // biHeight
        dib[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib[14..16].copy_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib[16..20].copy_from_slice(&0u32.to_le_bytes()); // BI_RGB
        dib[40..44].copy_from_slice(&[0x10, 0x20, 0x30, 0xFF]);
        dib[44..48].copy_from_slice(&[0x40, 0x50, 0x60, 0xFF]);

        let png = dib_to_png(&dib).expect("dib_to_png");
        assert!(png.starts_with(PNG_SIGNATURE));
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
    }

    #[test]
    fn composes_task_with_caption_and_images() {
        let p = PathBuf::from(if cfg!(windows) { r"C:\tmp\img.png" } else { "/tmp/img.png" });
        assert_eq!(compose_task_with_images("  fix layout  ", &[]), "fix layout");
        assert_eq!(
            compose_task_with_images("", std::slice::from_ref(&p)),
            p.to_string_lossy()
        );
        assert_eq!(
            compose_task_with_images("fix layout", std::slice::from_ref(&p)),
            format!("fix layout\n{}", p.to_string_lossy())
        );
    }
}
