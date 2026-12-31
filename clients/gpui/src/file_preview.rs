//! Native rich previews for non-text and specialized files in the GPUI Browser:
//! - Images (PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, TGA, QOI, PNM, HDR, DDS, EXR) with zoom controls
//! - 3D meshes (binary & ASCII STL, Wavefront OBJ) with pure-Rust Z-buffered shaded preview & orbit
//! - PDF documents (version, page count, title, size + quick actions)
//! - ZIP-based archives (ZIP, JAR, WHL, APK, IPA, EPUB, DOCX, XLSX, PPTX) with entry table
//! - Audio & video media cards (WAV/FLAC/MP3/OGG/MP4/MOV/WebM/MKV/AVI metadata + quick actions)
//! - General binary / font / oversized inspector (magic-type detection + 2 KB hex/ASCII dump)

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, App, ClickEvent, Context, FocusHandle, Focusable, FontWeight, Image,
    ImageFormat, ObjectFit, SharedString, Window,
};

use crate::theme;
use crate::tokens::{self, MONO, SYSTEM};
use crate::worktree_git as wg;

/// Max file size loaded into memory for image / 3D / archive previews (64 MB).
const PREVIEW_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Bytes read for hex / magic inspection of arbitrary or oversized binaries.
const HEX_INSPECT_BYTES: usize = 2048;

const ZOOM_STEPS: &[f32] = &[0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];

const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "tga", "qoi", "pnm", "ppm",
    "pgm", "pbm", "hdr", "dds", "exr",
];
const MODEL_3D_EXTS: &[&str] = &["stl", "obj"];
const PDF_EXTS: &[&str] = &["pdf"];
const ARCHIVE_EXTS: &[&str] = &[
    "zip", "jar", "whl", "apk", "ipa", "epub", "docx", "xlsx", "pptx",
];
const AUDIO_EXTS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "aiff", "wma"];
const VIDEO_EXTS: &[&str] = &["mp4", "mov", "webm", "mkv", "avi", "m4v", "wmv", "flv"];

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether `path` should open directly in `FilePreview` rather than the text
/// editor (images, 3D models — including ASCII STL/OBJ — PDFs, archives,
/// audio/video). SVG, CSV/TSV, Markdown, and HTML stay in `CodeEditor` with
/// their own preview toggle so users can both view and edit them.
pub fn prefers_preview(path: &Path) -> bool {
    let ext = ext_of(path);
    IMAGE_EXTS.contains(&ext.as_str())
        || MODEL_3D_EXTS.contains(&ext.as_str())
        || PDF_EXTS.contains(&ext.as_str())
        || ARCHIVE_EXTS.contains(&ext.as_str())
        || AUDIO_EXTS.contains(&ext.as_str())
        || VIDEO_EXTS.contains(&ext.as_str())
}

// --- Loaded preview payloads (computed on background executor) ---

pub enum LoadedPreview {
    Image {
        image: Arc<Image>,
        width: u32,
        height: u32,
        format: String,
        size: u64,
    },
    Model3D {
        mesh: Arc<Mesh3D>,
        rendered: Arc<Image>,
        format: String,
        size: u64,
    },
    Pdf {
        version: Option<String>,
        pages: Option<usize>,
        title: Option<String>,
        size: u64,
    },
    Archive {
        format: String,
        entries: Vec<ArchiveEntry>,
        total_files: usize,
        total_uncompressed: u64,
        size: u64,
    },
    Media {
        kind: &'static str,
        format: String,
        details: Vec<(String, String)>,
        size: u64,
    },
    Binary {
        detected_type: String,
        hex_rows: Vec<HexRow>,
        truncated: bool,
        size: u64,
    },
    Error(String),
}

#[derive(Clone, Debug)]
pub struct ArchiveEntry {
    pub name: String,
    pub uncompressed: u64,
    #[allow(dead_code)]
    pub compressed: u64,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct HexRow {
    pub offset: usize,
    pub hex: String,
    pub ascii: String,
}

/// Load and prepare a preview payload off the UI thread.
pub fn load_preview(path: &Path) -> LoadedPreview {
    let Ok(meta) = std::fs::metadata(path) else {
        return LoadedPreview::Error("File not found on disk".into());
    };
    if meta.is_dir() {
        return LoadedPreview::Error("A directory".into());
    }
    let size = meta.len();
    let ext = ext_of(path);

    if IMAGE_EXTS.contains(&ext.as_str()) {
        return load_image_preview(path, &ext, size);
    }
    if MODEL_3D_EXTS.contains(&ext.as_str()) {
        return load_model_preview(path, &ext, size);
    }
    if PDF_EXTS.contains(&ext.as_str()) {
        return load_pdf_preview(path, size);
    }
    if ARCHIVE_EXTS.contains(&ext.as_str()) {
        return load_archive_preview(path, &ext, size);
    }
    if AUDIO_EXTS.contains(&ext.as_str()) || VIDEO_EXTS.contains(&ext.as_str()) {
        return load_media_preview(path, &ext, size);
    }
    load_binary_preview(path, &ext, size)
}

fn load_image_preview(path: &Path, ext: &str, size: u64) -> LoadedPreview {
    if size > PREVIEW_MAX_BYTES {
        return LoadedPreview::Error(format!(
            "Image is too large to preview ({})",
            human_size(size)
        ));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return LoadedPreview::Error(format!("Cannot read image: {e}")),
    };
    let native_fmt = match ext {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        "bmp" => Some(ImageFormat::Bmp),
        "ico" => Some(ImageFormat::Ico),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        _ => None,
    };

    // Read pixel dimensions cleanly via `image` crate (header-only when possible).
    let dims = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());

    if let Some(fmt) = native_fmt {
        if let Some((width, height)) = dims {
            let image = Arc::new(Image::from_bytes(fmt, bytes));
            return LoadedPreview::Image {
                image,
                width,
                height,
                format: ext.to_ascii_uppercase(),
                size,
            };
        }
    }

    // Fallback or uncommon format (TGA, QOI, PNM, HDR, DDS, EXR, or mismatched ext):
    // decode with `image` and re-encode as PNG for GPUI.
    match image::load_from_memory(&bytes) {
        Ok(decoded) => {
            let width = decoded.width();
            let height = decoded.height();
            let mut png = Vec::new();
            if decoded
                .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .is_ok()
            {
                let image = Arc::new(Image::from_bytes(ImageFormat::Png, png));
                LoadedPreview::Image {
                    image,
                    width,
                    height,
                    format: ext.to_ascii_uppercase(),
                    size,
                }
            } else {
                LoadedPreview::Error("Cannot encode image for preview".into())
            }
        }
        Err(_) => load_binary_preview(path, ext, size),
    }
}

// --- 3D Mesh (Binary/ASCII STL + Wavefront OBJ) + Software Rasterizer ---

#[derive(Clone, Copy, Debug)]
struct Vec3(f32, f32, f32);

impl Vec3 {
    fn sub(self, o: Self) -> Self {
        Self(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
    fn cross(self, o: Self) -> Self {
        Self(
            self.1 * o.2 - self.2 * o.1,
            self.2 * o.0 - self.0 * o.2,
            self.0 * o.1 - self.1 * o.0,
        )
    }
    fn dot(self, o: Self) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn norm(self) -> Self {
        let len = self.dot(self).sqrt();
        if len > 1e-8 {
            Self(self.0 / len, self.1 / len, self.2 / len)
        } else {
            Self(0.0, 0.0, 1.0)
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Tri {
    v: [Vec3; 3],
    n: Vec3,
}

#[derive(Debug)]
pub struct Mesh3D {
    tris: Vec<Tri>,
    min: Vec3,
    max: Vec3,
    center: Vec3,
    radius: f32,
}

impl Mesh3D {
    fn from_tris(tris: Vec<Tri>) -> Option<Self> {
        if tris.is_empty() {
            return None;
        }
        let mut min = Vec3(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for t in &tris {
            for v in t.v {
                if !v.0.is_finite() || !v.1.is_finite() || !v.2.is_finite() {
                    continue;
                }
                min.0 = min.0.min(v.0);
                min.1 = min.1.min(v.1);
                min.2 = min.2.min(v.2);
                max.0 = max.0.max(v.0);
                max.1 = max.1.max(v.1);
                max.2 = max.2.max(v.2);
            }
        }
        if !min.0.is_finite() || !max.0.is_finite() {
            return None;
        }
        let center = Vec3(
            (min.0 + max.0) * 0.5,
            (min.1 + max.1) * 0.5,
            (min.2 + max.2) * 0.5,
        );
        let dx = max.0 - min.0;
        let dy = max.1 - min.1;
        let dz = max.2 - min.2;
        let radius = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4) * 0.5;
        Some(Self {
            tris,
            min,
            max,
            center,
            radius,
        })
    }

    pub fn dims(&self) -> (f32, f32, f32) {
        (
            (self.max.0 - self.min.0).abs(),
            (self.max.1 - self.min.1).abs(),
            (self.max.2 - self.min.2).abs(),
        )
    }

    pub fn tri_count(&self) -> usize {
        self.tris.len()
    }
}

fn parse_stl(bytes: &[u8]) -> Option<(Mesh3D, &'static str)> {
    // Check binary STL exact length first (even if the 80-byte header starts with "solid").
    if bytes.len() >= 84 {
        let count = u32::from_le_bytes(bytes[80..84].try_into().ok()?) as usize;
        let expected = 84usize.saturating_add(count.saturating_mul(50));
        if count > 0 && expected == bytes.len() {
            let mut tris = Vec::with_capacity(count.min(2_000_000));
            for i in 0..count {
                let o = 84 + i * 50;
                let f = |off: usize| -> f32 {
                    f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
                };
                let v0 = Vec3(f(o + 12), f(o + 16), f(o + 20));
                let v1 = Vec3(f(o + 24), f(o + 28), f(o + 32));
                let v2 = Vec3(f(o + 36), f(o + 40), f(o + 44));
                let n = v1.sub(v0).cross(v2.sub(v0)).norm();
                tris.push(Tri { v: [v0, v1, v2], n });
            }
            return Mesh3D::from_tris(tris).map(|m| (m, "Binary STL"));
        }
    }
    // ASCII STL fallback.
    let text = std::str::from_utf8(bytes).ok()?;
    let mut tris = Vec::new();
    let mut verts: Vec<Vec3> = Vec::with_capacity(3);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("vertex") {
            let mut nums = rest
                .split_whitespace()
                .filter_map(|s| s.parse::<f32>().ok());
            if let (Some(x), Some(y), Some(z)) = (nums.next(), nums.next(), nums.next()) {
                verts.push(Vec3(x, y, z));
                if verts.len() == 3 {
                    let (v0, v1, v2) = (verts[0], verts[1], verts[2]);
                    let n = v1.sub(v0).cross(v2.sub(v0)).norm();
                    tris.push(Tri { v: [v0, v1, v2], n });
                    verts.clear();
                }
            }
        }
    }
    Mesh3D::from_tris(tris).map(|m| (m, "ASCII STL"))
}

fn parse_obj(bytes: &[u8]) -> Option<(Mesh3D, &'static str)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("v ") {
            let mut nums = rest
                .split_whitespace()
                .filter_map(|s| s.parse::<f32>().ok());
            if let (Some(x), Some(y), Some(z)) = (nums.next(), nums.next(), nums.next()) {
                verts.push(Vec3(x, y, z));
            }
        } else if let Some(rest) = trimmed.strip_prefix("f ") {
            let idxs: Vec<usize> = rest
                .split_whitespace()
                .filter_map(|tok| {
                    let raw = tok.split('/').next()?.parse::<isize>().ok()?;
                    let idx = if raw > 0 {
                        (raw - 1) as usize
                    } else if raw < 0 {
                        verts.len().checked_add_signed(raw)?
                    } else {
                        return None;
                    };
                    (idx < verts.len()).then_some(idx)
                })
                .collect();
            if idxs.len() >= 3 {
                let v0 = verts[idxs[0]];
                for pair in idxs[1..].windows(2) {
                    let v1 = verts[pair[0]];
                    let v2 = verts[pair[1]];
                    let n = v1.sub(v0).cross(v2.sub(v0)).norm();
                    tris.push(Tri { v: [v0, v1, v2], n });
                }
            }
        }
    }
    Mesh3D::from_tris(tris).map(|m| (m, "Wavefront OBJ"))
}

/// Render a shaded orthographic 3D preview to PNG bytes.
/// `yaw` rotates around Z (up in CAD/STL); `pitch` tilts camera elevation.
fn rasterize_mesh_png(mesh: &Mesh3D, yaw: f32, pitch: f32, dark: bool) -> Option<Vec<u8>> {
    const W: usize = 720;
    const H: usize = 520;
    let bg: [u8; 4] = if dark {
        [24, 27, 33, 255]
    } else {
        [243, 244, 247, 255]
    };
    let mut pixels = vec![0u8; W * H * 4];
    for px_chunk in pixels.chunks_exact_mut(4) {
        px_chunk.copy_from_slice(&bg);
    }
    let mut zbuf = vec![f32::NEG_INFINITY; W * H];

    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();

    // Rotate around Z (CAD up), then tilt around X.
    let project = |p: Vec3| -> Vec3 {
        let q = p.sub(mesh.center);
        let x1 = q.0 * cy - q.1 * sy;
        let y1 = q.0 * sy + q.1 * cy;
        let z1 = q.2;
        let x2 = x1;
        let y2 = y1 * cp - z1 * sp;
        let z2 = y1 * sp + z1 * cp;
        // Screen X = x2, Screen Y = -z2 (Z up), Depth = -y2 (into camera).
        Vec3(x2, z2, -y2)
    };
    let rotate_dir = |n: Vec3| -> Vec3 {
        let x1 = n.0 * cy - n.1 * sy;
        let y1 = n.0 * sy + n.1 * cy;
        let z1 = n.2;
        let y2 = y1 * cp - z1 * sp;
        let z2 = y1 * sp + z1 * cp;
        Vec3(x1, z2, -y2).norm()
    };

    let scale = (W.min(H) as f32 * 0.42) / mesh.radius.max(1e-4);
    let cx = W as f32 * 0.5;
    let cy_s = H as f32 * 0.5;

    let key_light = Vec3(0.45, 0.72, 0.52).norm();
    let rim_light = Vec3(-0.65, -0.35, 0.67).norm();
    let base_col: [f32; 3] = if dark {
        [98.0, 186.0, 214.0]
    } else {
        [48.0, 134.0, 168.0]
    };

    // Subsample only if an enormous mesh (> 400k tris) would slow down interactive orbit.
    let step = (mesh.tris.len() / 400_000).max(1);
    for tri in mesh.tris.iter().step_by(step) {
        let p0 = project(tri.v[0]);
        let p1 = project(tri.v[1]);
        let p2 = project(tri.v[2]);

        let sx0 = cx + p0.0 * scale;
        let sy0 = cy_s - p0.1 * scale;
        let sx1 = cx + p1.0 * scale;
        let sy1 = cy_s - p1.1 * scale;
        let sx2 = cx + p2.0 * scale;
        let sy2 = cy_s - p2.1 * scale;

        let area = (sx1 - sx0) * (sy2 - sy0) - (sy1 - sy0) * (sx2 - sx0);
        if area.abs() < 0.05 {
            continue;
        }
        let inv_area = 1.0 / area;

        let min_x = sx0.min(sx1).min(sx2).floor().max(0.0) as usize;
        let max_x = sx0.max(sx1).max(sx2).ceil().min((W - 1) as f32) as usize;
        let min_y = sy0.min(sy1).min(sy2).floor().max(0.0) as usize;
        let max_y = sy0.max(sy1).max(sy2).ceil().min((H - 1) as f32) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let rn = rotate_dir(tri.n);
        // Two-sided lighting so STL shells with inconsistent winding still shade cleanly.
        let n = if rn.2 < 0.0 {
            Vec3(-rn.0, -rn.1, -rn.2)
        } else {
            rn
        };
        let d_key = n.dot(key_light).max(0.0);
        let d_rim = n.dot(rim_light).max(0.0);
        let shade = (0.24 + 0.64 * d_key + 0.22 * d_rim).min(1.12);
        let r = (base_col[0] * shade + 18.0 * d_key).clamp(0.0, 255.0) as u8;
        let g = (base_col[1] * shade + 20.0 * d_key).clamp(0.0, 255.0) as u8;
        let b = (base_col[2] * shade + 26.0 * d_rim).clamp(0.0, 255.0) as u8;

        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            for x in min_x..=max_x {
                let px_f = x as f32 + 0.5;
                let w0 = ((sx1 - px_f) * (sy2 - py) - (sy1 - py) * (sx2 - px_f)) * inv_area;
                let w1 = ((sx2 - px_f) * (sy0 - py) - (sy2 - py) * (sx0 - px_f)) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                    let z = w0 * p0.2 + w1 * p1.2 + w2 * p2.2;
                    let idx = y * W + x;
                    if z > zbuf[idx] {
                        zbuf[idx] = z;
                        let o = idx * 4;
                        pixels[o] = r;
                        pixels[o + 1] = g;
                        pixels[o + 2] = b;
                        pixels[o + 3] = 255;
                    }
                }
            }
        }
    }

    let img_buf = image::RgbaImage::from_raw(W as u32, H as u32, pixels)?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img_buf)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

fn load_model_preview(path: &Path, ext: &str, size: u64) -> LoadedPreview {
    if size > PREVIEW_MAX_BYTES {
        return LoadedPreview::Error(format!(
            "3D model is too large to preview ({})",
            human_size(size)
        ));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return LoadedPreview::Error(format!("Cannot read 3D model: {e}")),
    };
    let parsed = match ext {
        "stl" => parse_stl(&bytes),
        "obj" => parse_obj(&bytes),
        _ => None,
    };
    let Some((mesh, fmt)) = parsed else {
        return load_binary_preview(path, ext, size);
    };
    let dark = theme::is_dark();
    let Some(png) = rasterize_mesh_png(&mesh, 0.72, 0.52, dark) else {
        return LoadedPreview::Error("Failed to render 3D preview".into());
    };
    LoadedPreview::Model3D {
        mesh: Arc::new(mesh),
        rendered: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
        format: fmt.to_string(),
        size,
    }
}

// --- PDF Metadata Preview ---

fn load_pdf_preview(path: &Path, size: u64) -> LoadedPreview {
    let bytes = match read_capped(path, 8 * 1024 * 1024) {
        Ok(b) => b,
        Err(e) => return LoadedPreview::Error(format!("Cannot read PDF: {e}")),
    };
    let (version, pages, title) = parse_pdf_meta(&bytes);
    LoadedPreview::Pdf {
        version,
        pages,
        title,
        size,
    }
}

fn parse_pdf_meta(bytes: &[u8]) -> (Option<String>, Option<usize>, Option<String>) {
    let version = bytes
        .get(..16)
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.strip_prefix("%PDF-"))
        .map(|s| {
            let v: String = s
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            format!("PDF {v}")
        })
        .filter(|v| v.len() > 4);

    // Lightweight scan for `/Type /Page` (excluding `/Type /Pages`) and `/Title (...)`.
    let text = String::from_utf8_lossy(bytes);
    let mut pages = 0usize;
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("/Type") {
        let after = rest[pos + 5..].trim_start();
        if let Some(tail) = after.strip_prefix("/Page") {
            let next = tail.chars().next().unwrap_or(' ');
            if !next.is_ascii_alphabetic() {
                pages += 1;
            }
        }
        rest = &rest[pos + 5..];
    }

    let title = text.find("/Title").and_then(|pos| {
        let after = text[pos + 6..].trim_start();
        let after = after.strip_prefix('(')?;
        let end = after.find(')')?;
        let raw = after[..end].trim();
        (!raw.is_empty() && raw.chars().all(|c| !c.is_control())).then(|| raw.to_string())
    });

    (version, (pages > 0).then_some(pages), title)
}

// --- ZIP Archive Listing (Zero extra dependencies) ---

fn load_archive_preview(path: &Path, ext: &str, size: u64) -> LoadedPreview {
    if size > PREVIEW_MAX_BYTES {
        return load_binary_preview(path, ext, size);
    }
    let Ok(bytes) = std::fs::read(path) else {
        return LoadedPreview::Error("Cannot read archive".into());
    };
    let Some((entries, total_files, total_uncompressed)) = parse_zip_directory(&bytes) else {
        return load_binary_preview(path, ext, size);
    };
    LoadedPreview::Archive {
        format: ext.to_ascii_uppercase(),
        entries,
        total_files,
        total_uncompressed,
        size,
    }
}

fn parse_zip_directory(bytes: &[u8]) -> Option<(Vec<ArchiveEntry>, usize, u64)> {
    const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const CD_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
    if bytes.len() < 22 {
        return None;
    }
    let search_start = bytes.len().saturating_sub(65_557);
    let eocd_pos = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&i| bytes[i..i + 4] == EOCD_SIG)?;
    let cd_size = u32::from_le_bytes(bytes[eocd_pos + 12..eocd_pos + 16].try_into().ok()?) as usize;
    let cd_off = u32::from_le_bytes(bytes[eocd_pos + 16..eocd_pos + 20].try_into().ok()?) as usize;
    let cd_end = cd_off.checked_add(cd_size)?.min(bytes.len());
    if cd_off >= bytes.len() {
        return None;
    }

    let mut pos = cd_off;
    let mut entries = Vec::new();
    let mut total_files = 0usize;
    let mut total_uncompressed = 0u64;
    while pos + 46 <= cd_end && bytes[pos..pos + 4] == CD_SIG {
        let compressed = u32::from_le_bytes(bytes[pos + 20..pos + 24].try_into().ok()?) as u64;
        let uncompressed = u32::from_le_bytes(bytes[pos + 24..pos + 28].try_into().ok()?) as u64;
        let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().ok()?) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().ok()?) as usize;
        let comment_len = u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().ok()?) as usize;
        let name_start = pos + 46;
        let name_end = name_start.checked_add(name_len)?;
        if name_end > cd_end {
            break;
        }
        let name = String::from_utf8_lossy(&bytes[name_start..name_end]).into_owned();
        let is_dir = name.ends_with('/');
        if !is_dir {
            total_files += 1;
            total_uncompressed = total_uncompressed.saturating_add(uncompressed);
        }
        if entries.len() < 500 {
            entries.push(ArchiveEntry {
                name,
                uncompressed,
                compressed,
                is_dir,
            });
        }
        pos = name_end
            .checked_add(extra_len)?
            .checked_add(comment_len)?;
    }
    Some((entries, total_files, total_uncompressed))
}

// --- Audio & Video Metadata Preview ---

fn load_media_preview(path: &Path, ext: &str, size: u64) -> LoadedPreview {
    let kind = if AUDIO_EXTS.contains(&ext) {
        "Audio"
    } else {
        "Video"
    };
    let mut details = Vec::new();
    if let Ok(head) = read_capped(path, 65_536) {
        if ext == "wav" {
            if let Some((sr, ch, bits, dur)) = parse_wav_header(&head) {
                details.push(("Sample Rate".into(), format!("{sr} Hz")));
                details.push(("Channels".into(), if ch == 1 { "Mono".into() } else if ch == 2 { "Stereo".into() } else { format!("{ch} ch") }));
                details.push(("Bit Depth".into(), format!("{bits}-bit")));
                if let Some(d) = dur {
                    details.push(("Duration".into(), format_duration(d)));
                }
            }
        } else if ext == "flac" && head.len() >= 42 && &head[..4] == b"fLaC" {
            let sr = ((head[18] as u32) << 12) | ((head[19] as u32) << 4) | ((head[20] as u32) >> 4);
            let ch = ((head[20] >> 1) & 0x07) + 1;
            let bits = (((head[20] & 1) << 4) | (head[21] >> 4)) + 1;
            let samples = (((head[21] & 0x0f) as u64) << 32)
                | ((head[22] as u64) << 24)
                | ((head[23] as u64) << 16)
                | ((head[24] as u64) << 8)
                | (head[25] as u64);
            if sr > 0 {
                details.push(("Sample Rate".into(), format!("{sr} Hz")));
                details.push(("Channels".into(), format!("{ch} ch")));
                details.push(("Bit Depth".into(), format!("{bits}-bit")));
                if samples > 0 {
                    details.push(("Duration".into(), format_duration(samples as f64 / sr as f64)));
                }
            }
        }
    }
    LoadedPreview::Media {
        kind,
        format: ext.to_ascii_uppercase(),
        details,
        size,
    }
}

fn parse_wav_header(bytes: &[u8]) -> Option<(u32, u16, u16, Option<f64>)> {
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12;
    let (mut sr, mut ch, mut bits, mut byte_rate, mut data_len) = (0u32, 0u16, 0u16, 0u32, None);
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            ch = u16::from_le_bytes(bytes[body + 2..body + 4].try_into().ok()?);
            sr = u32::from_le_bytes(bytes[body + 4..body + 8].try_into().ok()?);
            byte_rate = u32::from_le_bytes(bytes[body + 8..body + 12].try_into().ok()?);
            bits = u16::from_le_bytes(bytes[body + 14..body + 16].try_into().ok()?);
        } else if id == b"data" {
            data_len = Some(len as u64);
            break;
        }
        pos = body.saturating_add(len).saturating_add(len % 2);
    }
    if sr == 0 || ch == 0 {
        return None;
    }
    let dur = data_len
        .filter(|_| byte_rate > 0)
        .map(|n| n as f64 / byte_rate as f64);
    Some((sr, ch, bits, dur))
}

fn format_duration(secs: f64) -> String {
    let total = secs.round() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}

// --- General Binary / Hex Inspector ---

fn load_binary_preview(path: &Path, ext: &str, size: u64) -> LoadedPreview {
    let bytes = match read_capped(path, HEX_INSPECT_BYTES as u64) {
        Ok(b) => b,
        Err(e) => return LoadedPreview::Error(format!("Cannot read file: {e}")),
    };
    let detected_type = detect_magic_type(&bytes, ext);
    let mut hex_rows = Vec::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let mut hex = String::with_capacity(49);
        let mut ascii = String::with_capacity(16);
        for (j, &b) in chunk.iter().enumerate() {
            if j == 8 {
                hex.push(' ');
            }
            use std::fmt::Write;
            let _ = write!(hex, "{b:02x} ");
            ascii.push(if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            });
        }
        hex_rows.push(HexRow {
            offset: i * 16,
            hex: hex.trim_end().to_string(),
            ascii,
        });
    }
    LoadedPreview::Binary {
        detected_type,
        hex_rows,
        truncated: size > bytes.len() as u64,
        size,
    }
}

fn detect_magic_type(bytes: &[u8], ext: &str) -> String {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "PNG Image".into();
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return "JPEG Image".into();
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "GIF Image".into();
    }
    if bytes.starts_with(b"%PDF-") {
        return "PDF Document".into();
    }
    if bytes.starts_with(b"SQLite format 3\0") {
        return "SQLite 3 Database".into();
    }
    if bytes.starts_with(b"\0asm") {
        return "WebAssembly Module".into();
    }
    if bytes.starts_with(b"\x7fELF") {
        return "ELF Binary".into();
    }
    if bytes.starts_with(b"MZ") {
        return "Windows PE Executable / DLL".into();
    }
    if bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xce, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
    {
        return "Mach-O Binary".into();
    }
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return "GZIP Archive".into();
    }
    if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return "Zstandard Archive".into();
    }
    if bytes.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return "7-Zip Archive".into();
    }
    if bytes.starts_with(b"Rar!") {
        return "RAR Archive".into();
    }
    if bytes.starts_with(b"wOFF") {
        return "WOFF Font".into();
    }
    if bytes.starts_with(b"wOF2") {
        return "WOFF2 Font".into();
    }
    if bytes.starts_with(&[0x00, 0x01, 0x00, 0x00]) || bytes.starts_with(b"OTTO") {
        return "TrueType / OpenType Font".into();
    }
    if bytes.starts_with(b"PAR1") {
        return "Apache Parquet".into();
    }
    if bytes.starts_with(&[0x50, 0x4b, 0x03, 0x04]) {
        return "ZIP Archive".into();
    }
    if !ext.is_empty() {
        format!("{} Binary File", ext.to_ascii_uppercase())
    } else {
        "Binary File".into()
    }
}

fn read_capped(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let f = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(max_bytes).read_to_end(&mut buf)?;
    Ok(buf)
}

fn human_size(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{:.2} MB", n as f64 / 1024.0 / 1024.0),
    }
}

// --- Interactive GPUI FilePreview View ---

pub struct FilePreview {
    focus_handle: FocusHandle,
    path: PathBuf,
    payload: LoadedPreview,
    /// `None` = Fit to viewport; `Some(scale)` = explicit zoom factor.
    zoom: Option<f32>,
    /// 3D orbit camera angles (radians).
    yaw: f32,
    pitch: f32,
    rerendering_3d: bool,
}

impl Focusable for FilePreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl FilePreview {
    pub fn new(path: PathBuf, payload: LoadedPreview, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            path,
            payload,
            zoom: None,
            yaw: 0.72,
            pitch: 0.52,
            rerendering_3d: false,
        }
    }

    fn zoom_in(&mut self, cx: &mut Context<Self>) {
        let cur = self.zoom.unwrap_or(1.0);
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .find(|&z| z > cur + 0.01)
            .unwrap_or(*ZOOM_STEPS.last().unwrap());
        self.zoom = Some(next);
        cx.notify();
    }

    fn zoom_out(&mut self, cx: &mut Context<Self>) {
        let cur = self.zoom.unwrap_or(1.0);
        let next = ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&z| z < cur - 0.01)
            .unwrap_or(ZOOM_STEPS[0]);
        self.zoom = Some(next);
        cx.notify();
    }

    fn set_3d_view(&mut self, yaw: f32, pitch: f32, cx: &mut Context<Self>) {
        let LoadedPreview::Model3D { mesh, .. } = &self.payload else {
            return;
        };
        self.yaw = yaw;
        self.pitch = pitch.clamp(-1.52, 1.52);
        let mesh = Arc::clone(mesh);
        let (y, p, dark) = (self.yaw, self.pitch, theme::is_dark());
        self.rerendering_3d = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let png = cx
                .background_executor()
                .spawn(async move { rasterize_mesh_png(&mesh, y, p, dark) })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.rerendering_3d = false;
                if let (Some(png), LoadedPreview::Model3D { rendered, .. }) = (png, &mut v.payload) {
                    *rendered = Arc::new(Image::from_bytes(ImageFormat::Png, png));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_external(&self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        cx.spawn(async move |_, cx| {
            let p = path.clone();
            let ok = cx
                .background_executor()
                .spawn(async move { wg::open_in_default_app(&p) })
                .await;
            if !ok {
                cx.update(|cx| cx.reveal_path(&path));
            }
        })
        .detach();
    }

    fn reveal_external(&self, cx: &mut Context<Self>) {
        cx.reveal_path(&self.path);
    }

    fn action_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let btn = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px(px(12.))
                .h(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .font_family(SYSTEM)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .when(primary, |d| {
                    d.bg(tokens::accent())
                        .text_color(gpui::rgb(0x0b1117))
                        .hover(|s| s.opacity(0.9))
                })
                .when(!primary, |d| {
                    d.border_1()
                        .border_color(tokens::separator())
                        .text_color(tokens::ink())
                        .hover(|s| s.bg(tokens::row_hover()))
                })
                .child(label)
        };
        let reveal_label = if cfg!(target_os = "macos") {
            "Reveal in Finder"
        } else if cfg!(windows) {
            "Reveal in Explorer"
        } else {
            "Reveal in Folder"
        };
        div()
            .flex()
            .flex_row()
            .gap(px(8.))
            .child(
                btn("preview-open-default", "Open in Default App", true)
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.open_external(cx))),
            )
            .child(
                btn("preview-reveal-file", reveal_label, false)
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reveal_external(cx))),
            )
    }

    fn render_image(
        &self,
        image: &Arc<Image>,
        width: u32,
        height: u32,
        format: &str,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let ctrl_btn = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(22.))
                .rounded(px(5.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .font_family(MONO)
                .text_size(px(11.))
                .when(active, |d| {
                    d.bg(tokens::alpha(tokens::accent(), 0.2))
                        .text_color(tokens::accent())
                })
                .when(!active, |d| {
                    d.text_color(tokens::ink_dim())
                        .hover(|s| s.bg(tokens::row_hover()).text_color(tokens::ink()))
                })
                .child(label)
        };

        let zoom_label = match self.zoom {
            None => "Fit".to_string(),
            Some(z) => format!("{}%", (z * 100.0).round() as i32),
        };

        let body = match self.zoom {
            None => div()
                .id("img-preview-fit")
                .flex_1()
                .min_h_0()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    img(Arc::clone(image))
                        .max_w_full()
                        .max_h_full()
                        .object_fit(ObjectFit::Contain),
                ),
            Some(scale) => {
                let w = (width as f32 * scale).max(16.0);
                let h = (height as f32 * scale).max(16.0);
                div()
                    .id("img-preview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .p(px(16.))
                    .child(
                        div()
                            .min_w_full()
                            .min_h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(img(Arc::clone(image)).w(px(w)).h(px(h)).flex_none()),
                    )
            }
        };

        let bar = div()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .border_t_1()
            .border_color(tokens::hairline())
            .bg(tokens::sidebar_tint())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(format!("{format}  ·  {width} × {height} px  ·  {}", human_size(size))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        ctrl_btn("img-zoom-out", "−", false)
                            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.zoom_out(cx))),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .text_center()
                            .font_family(MONO)
                            .text_size(px(11.))
                            .text_color(tokens::ink())
                            .child(zoom_label),
                    )
                    .child(
                        ctrl_btn("img-zoom-in", "+", false)
                            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.zoom_in(cx))),
                    )
                    .child(
                        ctrl_btn("img-zoom-100", "100%", self.zoom == Some(1.0)).on_click(
                            cx.listener(|v, _: &ClickEvent, _, cx| {
                                v.zoom = Some(1.0);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        ctrl_btn("img-zoom-fit", "Fit", self.zoom.is_none()).on_click(
                            cx.listener(|v, _: &ClickEvent, _, cx| {
                                v.zoom = None;
                                cx.notify();
                            }),
                        ),
                    ),
            );

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(body)
            .child(bar)
            .into_any_element()
    }

    fn render_model_3d(
        &self,
        mesh: &Arc<Mesh3D>,
        rendered: &Arc<Image>,
        format: &str,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (dx, dy, dz) = mesh.dims();
        let tris = mesh.tri_count();

        let view_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(22.))
                .rounded(px(5.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .font_family(MONO)
                .text_size(px(11.))
                .text_color(tokens::ink_dim())
                .hover(|s| s.bg(tokens::row_hover()).text_color(tokens::ink()))
                .child(label)
        };

        let controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .child(view_btn("m3d-iso", "Iso").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(0.72, 0.52, cx);
            })))
            .child(view_btn("m3d-front", "Front").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(0.0, 0.0, cx);
            })))
            .child(view_btn("m3d-top", "Top").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(0.0, 1.52, cx);
            })))
            .child(view_btn("m3d-side", "Side").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(std::f32::consts::FRAC_PI_2, 0.0, cx);
            })))
            .child(view_btn("m3d-left", "↺").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(v.yaw - 0.45, v.pitch, cx);
            })))
            .child(view_btn("m3d-right", "↻").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(v.yaw + 0.45, v.pitch, cx);
            })))
            .child(view_btn("m3d-up", "↑").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(v.yaw, v.pitch + 0.35, cx);
            })))
            .child(view_btn("m3d-down", "↓").on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.set_3d_view(v.yaw, v.pitch - 0.35, cx);
            })));

        let bar = div()
            .min_h(px(32.))
            .flex_none()
            .px(px(12.))
            .py(px(5.))
            .border_t_1()
            .border_color(tokens::hairline())
            .bg(tokens::sidebar_tint())
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(format!(
                        "{format}  ·  {dx:.1} × {dy:.1} × {dz:.1}  ·  {tris} tris  ·  {}",
                        human_size(size)
                    )),
            )
            .child(controls);

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        img(Arc::clone(rendered))
                            .max_w_full()
                            .max_h_full()
                            .rounded(px(8.))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(bar)
            .into_any_element()
    }

    fn render_info_card(
        &self,
        badge: &str,
        headline: &str,
        rows: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut grid = div().flex().flex_col().gap(px(6.)).w_full();
        for (k, v) in rows {
            grid = grid.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap(px(16.))
                    .font_family(SYSTEM)
                    .text_size(px(12.))
                    .child(div().text_color(tokens::ink_dim()).child(k))
                    .child(div().font_family(MONO).text_color(tokens::ink()).child(v)),
            );
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(theme::rgb(theme::bg()))
            .child(
                div()
                    .w(px(360.))
                    .max_w_full()
                    .p(px(20.))
                    .rounded(px(10.))
                    .bg(tokens::sidebar_tint())
                    .border_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .bg(tokens::alpha(tokens::accent(), 0.16))
                                    .font_family(MONO)
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens::accent())
                                    .child(badge.to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(SYSTEM)
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens::ink())
                                    .child(headline.to_string()),
                            ),
                    )
                    .child(grid)
                    .child(div().pt(px(4.)).child(self.action_buttons(cx))),
            )
            .into_any_element()
    }

    fn render_archive(
        &self,
        format: &str,
        entries: &[ArchiveEntry],
        total_files: usize,
        total_uncompressed: u64,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut list = div()
            .id("archive-preview-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.));
        for (i, entry) in entries.iter().enumerate() {
            let size_text = if entry.is_dir {
                "dir".to_string()
            } else {
                human_size(entry.uncompressed)
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("zip-entry-{i}")))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .when(i % 2 == 1, |d| d.bg(tokens::alpha(tokens::ink(), 0.025)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(MONO)
                            .text_size(px(11.5))
                            .text_color(if entry.is_dir {
                                tokens::ink_dim()
                            } else {
                                tokens::ink()
                            })
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(11.))
                            .text_color(tokens::ink_faint())
                            .child(size_text),
                    ),
            );
        }
        if total_files > entries.len() {
            list = list.child(
                div()
                    .pt(px(8.))
                    .px(px(8.))
                    .font_family(SYSTEM)
                    .text_size(px(11.))
                    .text_color(tokens::ink_faint())
                    .child(format!("Showing first {} entries of {total_files} files…", entries.len())),
            );
        }

        let bar = div()
            .h(px(32.))
            .flex_none()
            .px(px(12.))
            .border_t_1()
            .border_color(tokens::hairline())
            .bg(tokens::sidebar_tint())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(format!(
                        "{format} Archive  ·  {total_files} files  ·  {} unpacked ({} archive)",
                        human_size(total_uncompressed),
                        human_size(size)
                    )),
            )
            .child(
                div()
                    .id("archive-open-ext")
                    .cursor_pointer()
                    .font_family(SYSTEM)
                    .text_size(px(11.))
                    .text_color(tokens::accent())
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.open_external(cx)))
                    .child("Open in Default App"),
            );

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(list)
            .child(bar)
            .into_any_element()
    }

    fn render_binary(
        &self,
        detected_type: &str,
        hex_rows: &[HexRow],
        truncated: bool,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut dump = div()
            .id("binary-hex-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.));
        for (i, row) in hex_rows.iter().enumerate() {
            dump = dump.child(
                div()
                    .id(SharedString::from(format!("hex-row-{i}")))
                    .flex()
                    .flex_row()
                    .gap(px(14.))
                    .font_family(MONO)
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .child(
                        div()
                            .w(px(58.))
                            .flex_none()
                            .text_color(tokens::ink_faint())
                            .child(format!("{:08x}", row.offset)),
                    )
                    .child(
                        div()
                            .w(px(330.))
                            .flex_none()
                            .text_color(tokens::ink())
                            .child(row.hex.clone()),
                    )
                    .child(div().text_color(tokens::ink_dim()).child(row.ascii.clone())),
            );
        }
        if truncated {
            dump = dump.child(
                div()
                    .pt(px(8.))
                    .font_family(SYSTEM)
                    .text_size(px(11.))
                    .text_color(tokens::ink_faint())
                    .child(format!(
                        "Showing first {} of {}",
                        human_size(HEX_INSPECT_BYTES as u64),
                        human_size(size)
                    )),
            );
        }

        let header = div()
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(tokens::hairline())
            .bg(tokens::sidebar_tint())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .font_family(SYSTEM)
                    .text_size(px(12.))
                    .text_color(tokens::ink())
                    .child(format!("{detected_type}  ·  {}", human_size(size))),
            )
            .child(self.action_buttons(cx));

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(header)
            .child(dump)
            .into_any_element()
    }
}

impl Render for FilePreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filename = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("File")
            .to_string();
        let inner = match &self.payload {
            LoadedPreview::Image {
                image,
                width,
                height,
                format,
                size,
            } => self.render_image(image, *width, *height, format, *size, cx),
            LoadedPreview::Model3D {
                mesh,
                rendered,
                format,
                size,
            } => self.render_model_3d(mesh, rendered, format, *size, cx),
            LoadedPreview::Pdf {
                version,
                pages,
                title,
                size,
            } => {
                let mut rows = vec![("Size".into(), human_size(*size))];
                if let Some(v) = version {
                    rows.push(("Format".into(), v.clone()));
                }
                if let Some(p) = pages {
                    rows.push(("Pages".into(), p.to_string()));
                }
                if let Some(t) = title {
                    rows.push(("Title".into(), t.clone()));
                }
                self.render_info_card("PDF", &filename, rows, cx)
            }
            LoadedPreview::Archive {
                format,
                entries,
                total_files,
                total_uncompressed,
                size,
            } => self.render_archive(format, entries, *total_files, *total_uncompressed, *size, cx),
            LoadedPreview::Media {
                kind,
                format,
                details,
                size,
            } => {
                let mut rows = vec![
                    ("Type".into(), format!("{kind} ({format})")),
                    ("Size".into(), human_size(*size)),
                ];
                rows.extend(details.iter().cloned());
                self.render_info_card(format, &filename, rows, cx)
            }
            LoadedPreview::Binary {
                detected_type,
                hex_rows,
                truncated,
                size,
            } => self.render_binary(detected_type, hex_rows, *truncated, *size, cx),
            LoadedPreview::Error(msg) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .font_family(SYSTEM)
                .text_size(px(12.))
                .text_color(tokens::ink_faint())
                .child(msg.clone())
                .into_any_element(),
        };

        div()
            .id("file-preview-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_h_0()
            .child(inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_preview_covers_images_3d_pdf_archives_and_media() {
        for p in [
            "a.png", "b.JPG", "c.webp", "d.gif", "e.stl", "f.OBJ", "g.pdf", "h.zip", "i.mp3",
            "j.mp4",
        ] {
            assert!(prefers_preview(Path::new(p)), "{p} should prefer preview");
        }
        for p in ["a.rs", "b.py", "c.md", "d.svg", "e.csv", "f.json"] {
            assert!(!prefers_preview(Path::new(p)), "{p} should stay in editor");
        }
    }

    #[test]
    fn parses_ascii_and_binary_stl_and_rasterizes_png() {
        let ascii = b"solid tri\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 20 5\nendloop\nendfacet\nendsolid tri\n";
        let (mesh, fmt) = parse_stl(ascii).expect("ascii stl");
        assert_eq!(fmt, "ASCII STL");
        assert_eq!(mesh.tri_count(), 1);
        assert_eq!(mesh.dims(), (10.0, 20.0, 5.0));
        let png = rasterize_mesh_png(&mesh, 0.72, 0.52, true).expect("png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Binary STL with 1 triangle (84 + 50 bytes)
        let mut bin = vec![0u8; 84 + 50];
        bin[..5].copy_from_slice(b"solid"); // Tricky binary STL starting with "solid"
        bin[80..84].copy_from_slice(&1u32.to_le_bytes());
        bin[84 + 12..84 + 16].copy_from_slice(&0.0f32.to_le_bytes());
        bin[84 + 24..84 + 28].copy_from_slice(&100.0f32.to_le_bytes());
        bin[84 + 40..84 + 44].copy_from_slice(&50.0f32.to_le_bytes());
        let (bmesh, bfmt) = parse_stl(&bin).expect("binary stl");
        assert_eq!(bfmt, "Binary STL");
        assert_eq!(bmesh.tri_count(), 1);
        assert_eq!(bmesh.dims(), (100.0, 50.0, 0.0));
    }

    #[test]
    fn parses_wavefront_obj_quad_and_triangle() {
        let obj = b"v 0 0 0\nv 4 0 0\nv 4 3 0\nv 0 3 2\nf 1 2 3 4\n";
        let (mesh, fmt) = parse_obj(obj).expect("obj");
        assert_eq!(fmt, "Wavefront OBJ");
        assert_eq!(mesh.tri_count(), 2);
        assert_eq!(mesh.dims(), (4.0, 3.0, 2.0));
    }

    #[test]
    fn parses_pdf_metadata_and_magic_types() {
        let pdf = b"%PDF-1.7\n1 0 obj<< /Type /Pages /Count 2 >>endobj\n2 0 obj<< /Type /Page >>endobj\n3 0 obj<< /Type /Page >>endobj\n4 0 obj<< /Title (Spec Doc) >>endobj\n";
        let (ver, pages, title) = parse_pdf_meta(pdf);
        assert_eq!(ver.as_deref(), Some("PDF 1.7"));
        assert_eq!(pages, Some(2));
        assert_eq!(title.as_deref(), Some("Spec Doc"));
        assert_eq!(detect_magic_type(b"SQLite format 3\0rest", "db"), "SQLite 3 Database");
        assert_eq!(detect_magic_type(b"\0asm\x01\0\0\0", "wasm"), "WebAssembly Module");
    }
}
