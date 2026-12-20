//! A worktree's files for the Files tree, and bounded reads of one file.
//! Ported from `WorktreePathIndex.enumerate` and `FileContentView.readContent`.

use serde::Serialize;
use std::io::{Read as IoRead, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Directory names skipped during the walk, even when showing hidden files.
pub const PRUNED: &[&str] = &[
    ".git",
    ".build",
    ".next",
    ".venv",
    ".turbo",
    ".cache",
    "node_modules",
    "Pods",
    "DerivedData",
    "build",
    "dist",
    "target",
    "__pycache__",
    "Carthage",
];

/// Walks stop here: a tree past it is not one anyone browses whole.
pub const MAX_ENTRIES: usize = 200_000;

/// A base64 file-read response must stay below the gateway's WebSocket frame
/// limit after encoding and JSON framing.
pub const MAX_READ_CHUNK: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Relative to the root, `/`-separated.
    pub path: String,
    pub dir: bool,
}

/// Every file and directory under `root`, relative and `/`-separated, depth
/// first in name order. Pruned names are skipped always, dot-names unless
/// `show_hidden`; symlinked directories are listed but never entered, and
/// macOS packages (`.app` and the like) are not walked into.
pub fn walk(root: &Path, show_hidden: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(String, bool, bool)> = read
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let ft = e.file_type().ok()?;
                let is_link = ft.is_symlink();
                let is_dir = if is_link {
                    std::fs::metadata(e.path())
                        .map(|m| m.is_dir())
                        .unwrap_or(false)
                } else {
                    ft.is_dir()
                };
                Some((name, is_dir, is_link))
            })
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        let mut subdirs = Vec::new();
        for (name, is_dir, is_link) in children {
            if is_dir && PRUNED.contains(&name.as_str()) {
                continue;
            }
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            out.push(Entry {
                path: rel.clone(),
                dir: is_dir,
            });
            if out.len() >= MAX_ENTRIES {
                return out;
            }
            if is_dir && !is_link && !is_package(&name) {
                subdirs.push((dir.join(&name), rel));
            }
        }
        // Reversed onto the stack so the first name is walked first.
        stack.extend(subdirs.into_iter().rev());
    }
    out
}

/// Bundles Finder shows as one file (`NSFileManager`'s
/// `skipsPackageDescendants`), by the extensions that matter in a worktree.
fn is_package(name: &str) -> bool {
    const EXT: &[&str] = &[
        "app",
        "framework",
        "xcframework",
        "bundle",
        "xcodeproj",
        "xcworkspace",
        "xcassets",
        "playground",
        "photoslibrary",
    ];
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXT.contains(&e))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Read {
    Text {
        text: String,
        size: u64,
    },
    /// A file requested as bytes. `b64` contains its bytes when requested,
    /// including bounded ranges used by media previews.
    Binary {
        size: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        b64: Option<String>,
    },
    TooLarge {
        size: u64,
    },
    Missing,
}

/// One file's text, when it is text and at most `max_bytes` long; with
/// `bytes`, a binary file's contents too.
pub fn read(path: &Path, max_bytes: u64, bytes: bool) -> Read {
    let Ok(meta) = std::fs::metadata(path) else {
        return Read::Missing;
    };
    if !meta.is_file() {
        return Read::Missing;
    }
    let size = meta.len();
    if size > max_bytes {
        return Read::TooLarge { size };
    }
    let Ok(data) = std::fs::read(path) else {
        return Read::Missing;
    };
    let binary = |data: &[u8]| Read::Binary {
        size,
        b64: bytes
            .then(|| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data)),
    };
    if data[..data.len().min(8000)].contains(&0) {
        return binary(&data);
    }
    match String::from_utf8(data) {
        Ok(text) => Read::Text { text, size },
        Err(e) => binary(e.as_bytes()),
    }
}

/// A bounded byte range from a file no larger than `max_bytes`.
/// `size` always reports the whole file, while `b64` carries only this range.
pub fn read_bytes(path: &Path, max_bytes: u64, offset: u64, chunk_bytes: u64) -> Read {
    let Ok(meta) = std::fs::metadata(path) else {
        return Read::Missing;
    };
    if !meta.is_file() {
        return Read::Missing;
    }
    let size = meta.len();
    if size > max_bytes {
        return Read::TooLarge { size };
    }
    let length = chunk_bytes.min(MAX_READ_CHUNK).min(size.saturating_sub(offset));
    let Ok(mut file) = std::fs::File::open(path) else {
        return Read::Missing;
    };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return Read::Missing;
    }
    let mut data = Vec::with_capacity(length as usize);
    if file.take(length).read_to_end(&mut data).is_err() {
        return Read::Missing;
    }
    Read::Binary {
        size,
        b64: Some(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            data,
        )),
    }
}

/// `path` made absolute and free of `.` / `..` without touching the disk,
/// so a request cannot climb out of the directory it names.
pub fn normalize(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// Whether `path` (normalized) lies in one of `roots`, the root itself
/// included.
pub fn within<'a>(path: &Path, roots: impl IntoIterator<Item = &'a str>) -> bool {
    let Some(path) = normalize(path) else {
        return false;
    };
    roots
        .into_iter()
        .filter_map(|r| normalize(Path::new(r)))
        .any(|r| path.starts_with(&r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_prunes_hides_and_orders() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        for p in [
            "a.txt",
            "src/main.rs",
            "node_modules/x/y.js",
            ".env",
            ".github/ci.yml",
            "App.app/Contents/x",
        ] {
            std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            std::fs::write(r.join(p), "x").unwrap();
        }
        let paths: Vec<String> = walk(r, false).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, vec!["App.app", "a.txt", "src", "src/main.rs"]);
        let hidden: Vec<String> = walk(r, true).into_iter().map(|e| e.path).collect();
        assert!(hidden.contains(&".github/ci.yml".to_string()));
        assert!(hidden.contains(&".env".to_string()));
        assert!(
            !hidden.iter().any(|p| p.starts_with("node_modules")),
            "pruned even when showing hidden"
        );
    }

    #[test]
    fn reads_text_and_refuses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let t = dir.path().join("t.txt");
        std::fs::write(&t, "héllo\n").unwrap();
        assert_eq!(
            read(&t, 100, false),
            Read::Text {
                text: "héllo\n".into(),
                size: 7
            }
        );
        assert_eq!(read(&t, 3, false), Read::TooLarge { size: 7 });
        let b = dir.path().join("b.bin");
        std::fs::write(&b, [1u8, 0, 2]).unwrap();
        assert_eq!(read(&b, 100, false), Read::Binary { size: 3, b64: None });
        // Asked for, a binary file's bytes come too; text stays text.
        assert_eq!(
            read(&b, 100, true),
            Read::Binary {
                size: 3,
                b64: Some("AQAC".into())
            }
        );
        assert!(matches!(read(&t, 100, true), Read::Text { .. }));
        assert_eq!(read(&dir.path().join("none"), 100, false), Read::Missing);
    }

    #[test]
    fn paths_stay_inside_their_roots() {
        // Absolute on this platform: Windows wants a drive.
        let abs = |p: &str| {
            if cfg!(windows) {
                format!("C:{p}")
            } else {
                p.to_string()
            }
        };
        let root = abs("/w/a");
        let inside = |p: &str| within(Path::new(&abs(p)), [root.as_str()]);
        assert!(inside("/w/a/src/x.rs"));
        assert!(inside("/w/a"));
        assert!(!inside("/w/a/../b/x"), "no climbing out");
        assert!(
            !inside("/w/ab/x"),
            "a sibling sharing a prefix is not inside"
        );
        assert!(!within(Path::new("relative/x"), [root.as_str()]));
    }
}
