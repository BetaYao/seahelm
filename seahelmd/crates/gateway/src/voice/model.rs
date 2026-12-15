//! The whisper model: which one, where it lives, and fetching it once.
//!
//! Models are large (hundreds of MB), so they live in the user's cache
//! (`~/.cache/seahelm/whisper/`), not with the gateway's settings, and are
//! fetched only when voice is turned on: huggingface.co first, then a copy on
//! ModelScope for networks that cannot reach it (mainland China; hf-mirror.com
//! now only redirects to huggingface.co). A fetch goes to `<file>.part` and
//! resumes from there; the file is renamed into place only once it is whole
//! and its SHA-256 is the one pinned here, so neither a half-fetched model nor
//! a mirror's altered one is ever loaded.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// A model one can pick: its name in config, its file, about how large it
/// is (for the settings page), the SHA-256 a fetched copy must have, and
/// where to fetch it, in order.
pub struct Model {
    pub name: &'static str,
    pub file: &'static str,
    pub megabytes: u32,
    pub note: &'static str,
    pub sha256: &'static str,
    pub sources: &'static [&'static str],
}

/// Quantised whisper.cpp models: large-v3-turbo handles Chinese and English
/// in one sentence well and runs about 10× real time on Apple Silicon's GPU.
///
/// The hashes are those of ggerganov/whisper.cpp on Hugging Face at revision
/// 5359861c, as the ModelScope copies declare them (their SOURCE.json for
/// turbo; the repository's file list for small). The copies after Hugging
/// Face are other people's, trusted for nothing but bytes: whatever does not
/// hash to the pin is thrown away. ModelScope reaches mainland China, but its
/// CDN can crawl (tens of KB/s); GitHub releases are the fallback.
pub const MODELS: &[Model] = &[
    Model {
        name: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        megabytes: 548,
        note: "best for Chinese and English mixed",
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        sources: &[
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
            "https://www.modelscope.cn/models/onemira/whisper-large-v3-turbo-ggml/resolve/master/ggml-large-v3-turbo-q5_0.bin",
            "https://github.com/Nightfolk/speech-models/releases/download/whisper-ggml-1/ggml-large-v3-turbo-q5_0.bin",
        ],
    },
    Model {
        name: "small-q5_1",
        file: "ggml-small-q5_1.bin",
        megabytes: 181,
        note: "fast, weaker on mixed languages",
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        sources: &[
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin",
            "https://www.modelscope.cn/models/cjc1887415157/whisper.cpp/resolve/master/ggml-small-q5_1.bin",
            "https://github.com/Odysseus56/dictate-models/releases/download/models-v1/ggml-small-q5_1.bin",
        ],
    },
];

pub const DEFAULT: &str = "large-v3-turbo-q5_0";

pub fn find(name: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.name == name)
}

/// `$SEAHELM_WHISPER_DIR`, else `~/.cache/seahelm/whisper`.
pub fn dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SEAHELM_WHISPER_DIR") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
    PathBuf::from(home).join(".cache/seahelm/whisper")
}

/// The file a configured model is read from: the user's own when they named
/// one, else the fetched one (whether it is there yet or not).
pub fn path_for(name: &str, own: Option<&str>) -> Result<PathBuf, String> {
    if let Some(p) = own.map(str::trim).filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let model = find(name).ok_or_else(|| format!("unknown whisper model {name}"))?;
    Ok(dir().join(model.file))
}

/// whisper.cpp's model files start with "ggml" read as a little-endian u32.
pub fn looks_like_model(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && u32::from_le_bytes(magic) == 0x6767_6d6c
}

/// Fetch `model` into `dir`, telling `progress` (bytes so far, bytes in all)
/// as it goes. Tries each source in turn; resumes a `.part` left by an
/// earlier try.
pub async fn fetch(model: &Model, dir: &Path, progress: impl Fn(u64, u64)) -> Result<PathBuf, String> {
    tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
    let done = dir.join(model.file);
    let part = dir.join(format!("{}.part", model.file));
    let http = reqwest::Client::builder()
        // ModelScope's file CDN refuses a request with no User-Agent (403).
        .user_agent(concat!("seahelm-gateway/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        // A stall, not a slow line: reqwest's read timeout restarts per chunk.
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for url in model.sources {
        let fetched = fetch_from(&http, url, &part, &progress).await;
        let checked = match fetched {
            Ok(()) => {
                let p = part.clone();
                let want = model.sha256;
                match tokio::task::spawn_blocking(move || sha256_of(&p)).await {
                    Ok(Ok(got)) if got == want => Ok(()),
                    Ok(Ok(got)) => {
                        // Not the model: whatever was fetched goes, so the next
                        // source starts clean.
                        let _ = tokio::fs::remove_file(&part).await;
                        Err(format!("SHA-256 {got} is not the model's"))
                    }
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            }
            Err(e) => Err(e),
        };
        match checked {
            Ok(()) => {
                tokio::fs::rename(&part, &done).await.map_err(|e| e.to_string())?;
                return Ok(done);
            }
            Err(e) => {
                eprintln!("seahelm-gateway: voice: fetching {url}: {e}");
                errors.push(format!("{}: {e}", host(url)));
            }
        }
    }
    Err(errors.join("; "))
}

/// An error with what caused it: reqwest's own line ("error sending request
/// for url …") says nothing about why.
fn describe(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url)
}

async fn fetch_from(http: &reqwest::Client, url: &str, part: &Path, progress: &impl Fn(u64, u64)) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;

    let have = tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0);
    let mut req = http.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut resp = req.send().await.map_err(|e| describe(&e))?;
    let status = resp.status();
    // A `.part` that is already whole: the range starts past the end.
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && have > 0 {
        let total = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(range_total);
        if total == Some(have) {
            return Ok(());
        }
        let _ = tokio::fs::remove_file(part).await;
        return Err("could not resume; the next try starts over".into());
    }
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
    let (mut got, total) = if resumed {
        let total = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(range_total).ok_or("no Content-Range")?;
        (have, total)
    } else {
        (0, resp.content_length().ok_or("no Content-Length")?)
    };
    let mut file = tokio::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(part).await.map_err(|e| e.to_string())?;
    progress(got, total);
    let mut told = got;
    while let Some(chunk) = resp.chunk().await.map_err(|e| describe(&e))? {
        if got + chunk.len() as u64 > total {
            return Err("more bytes than the server said".into());
        }
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        got += chunk.len() as u64;
        if got - told >= 4 << 20 {
            told = got;
            progress(got, total);
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    progress(got, total);
    if got != total {
        return Err(format!("stopped at {got} of {total} bytes"));
    }
    Ok(())
}

/// The whole length in a `Content-Range: bytes a-b/total` (or `*/total`).
fn range_total(v: &str) -> Option<u64> {
    v.rsplit('/').next()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_model_is_listed() {
        assert!(find(DEFAULT).is_some());
        assert!(find("nope").is_none());
    }

    #[test]
    fn an_own_model_path_wins() {
        assert_eq!(path_for(DEFAULT, Some(" /m/x.bin ")).unwrap(), PathBuf::from("/m/x.bin"));
        assert!(path_for(DEFAULT, None).unwrap().ends_with("ggml-large-v3-turbo-q5_0.bin"));
        assert!(path_for(DEFAULT, Some("")).unwrap().ends_with("ggml-large-v3-turbo-q5_0.bin"));
        assert!(path_for("nope", None).is_err());
    }

    #[test]
    fn every_model_is_pinned_and_has_somewhere_to_come_from() {
        for m in MODELS {
            assert_eq!(m.sha256.len(), 64, "{}", m.name);
            assert!(m.sources.iter().all(|u| u.starts_with("https://") && u.ends_with(m.file)), "{}", m.name);
            assert!(m.sources.len() >= 2, "{} needs a source reachable from mainland China", m.name);
        }
    }

    #[test]
    fn hashes_files() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_of(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn content_range_totals() {
        assert_eq!(range_total("bytes 100-199/200"), Some(200));
        assert_eq!(range_total("bytes */574041195"), Some(574041195));
        assert_eq!(range_total("bytes 0-1/*"), None);
    }

    #[test]
    fn a_model_file_is_told_by_its_magic() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("a.bin");
        std::fs::write(&good, 0x6767_6d6cu32.to_le_bytes()).unwrap();
        let bad = tmp.path().join("b.bin");
        std::fs::write(&bad, b"<html>").unwrap();
        assert!(looks_like_model(&good));
        assert!(!looks_like_model(&bad));
        assert!(!looks_like_model(&tmp.path().join("missing")));
    }
}
