//! The Files tree's own reads and writes: one directory's entries as the
//! tree expands it, and the context menu's new file, new folder, rename,
//! duplicate and move-to-trash. Ported from `FileTreeOutlineController`
//! (`childNodes`, `uniqueCopyURL` and its menu actions).
//!
//! Nothing here overwrites: a destination that exists is refused, as
//! `FileManager` refuses it.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirEntry {
    pub name: String,
    /// A directory itself; a symlink to one is not (the tree does not walk
    /// through links, as `.isDirectoryKey` does not follow them).
    pub dir: bool,
}

/// `dir`'s entries, unsorted (the client orders them its own way), dot-names
/// left out unless `show_hidden`. None when it cannot be read.
pub fn dir(dir: &Path, show_hidden: bool) -> Option<Vec<DirEntry>> {
    let read = std::fs::read_dir(dir).ok()?;
    Some(
        read.filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if !show_hidden && name.starts_with('.') {
                    return None;
                }
                let dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                Some(DirEntry { name, dir })
            })
            .collect(),
    )
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn already_exists(path: &Path) -> String {
    format!("“{}” already exists.", name_of(path))
}

/// A new file holding `text`; refused when anything is at `path`.
pub fn create_file(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                already_exists(path)
            } else {
                e.to_string()
            }
        })?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// A new, empty directory; its parent must exist.
pub fn create_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            already_exists(path)
        } else {
            e.to_string()
        }
    })
}

/// `from` renamed (or moved) to `to`, which must not exist.
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    if !exists(from) {
        return Err(format!("“{}” is gone.", name_of(from)));
    }
    // A case-only rename on a case-insensitive volume finds `to` "there".
    let same_entry =
        from.parent() == to.parent() && name_of(from).to_lowercase() == name_of(to).to_lowercase();
    if exists(to) && !same_entry {
        return Err(already_exists(to));
    }
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

/// Where a copy of `path` goes: `name copy.ext`, then `name copy 2.ext`, …
pub fn copy_name(path: &Path) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new("/"));
    let name = name_of(path);
    // A dot-file's leading dot is not an extension.
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], Some(&name[i + 1..])),
        _ => (name.as_str(), None),
    };
    let named = |suffix: String| match ext {
        Some(ext) => dir.join(format!("{base} {suffix}.{ext}")),
        None => dir.join(format!("{base} {suffix}")),
    };
    let mut candidate = named("copy".into());
    let mut n = 2;
    while exists(&candidate) {
        candidate = named(format!("copy {n}"));
        n += 1;
    }
    candidate
}

/// A copy of `path` beside it (`copy_name`), a directory copied whole and
/// its symlinks kept as links. Returns where it went.
pub fn duplicate(path: &Path) -> Result<PathBuf, String> {
    if !exists(path) {
        return Err(format!("“{}” is gone.", name_of(path)));
    }
    let dest = copy_name(path);
    copy_tree(path, &dest).map_err(|e| {
        // Leave no half copy behind.
        let _ = remove_tree(&dest);
        e.to_string()
    })?;
    Ok(dest)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        #[cfg(not(unix))]
        return std::fs::copy(from, to).map(|_| ());
    }
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        std::fs::set_permissions(to, meta.permissions())?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ())
}

fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    }
}

/// `path` moved to the user's Trash, where Finder can put it back.
#[cfg(target_os = "macos")]
pub fn trash(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    if !exists(path) {
        return Err(format!("“{}” is gone.", name_of(path)));
    }
    let ns = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&ns);
    let fm = NSFileManager::defaultManager();
    fm.trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| e.localizedDescription().to_string())
}

/// `path` moved to the Windows Recycle Bin (`SHFileOperationW` + `FOF_ALLOWUNDO`).
#[cfg(windows)]
pub fn trash(path: &Path) -> Result<(), String> {
    if !exists(path) {
        return Err(format!("“{}” is gone.", name_of(path)));
    }
    use std::ffi::c_void;
    const FO_DELETE: u32 = 0x0003;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;

    #[cfg_attr(target_pointer_width = "32", repr(C, packed(1)))]
    #[cfg_attr(not(target_pointer_width = "32"), repr(C))]
    struct ShFileOpStructW {
        hwnd: *mut c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(lp_file_op: *mut ShFileOpStructW) -> i32;
    }

    let raw = path.to_string_lossy();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('/', "\\");
    let wide: Vec<u16> = clean.encode_utf16().chain([0, 0]).collect();
    let mut op = ShFileOpStructW {
        hwnd: std::ptr::null_mut(),
        w_func: FO_DELETE,
        p_from: wide.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 || op.f_any_operations_aborted != 0 {
        return Err(format!(
            "could not move “{}” to Recycle Bin (error {rc})",
            name_of(path)
        ));
    }
    Ok(())
}

/// No Trash to move to on this platform yet: refused rather than deleted.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn trash(path: &Path) -> Result<(), String> {
    Err(format!(
        "moving “{}” to the trash is not supported on this system",
        name_of(path)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_lists_one_level_and_hides_dot_names() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("src")).unwrap();
        std::fs::write(t.path().join("src/a.rs"), "").unwrap();
        std::fs::write(t.path().join("README.md"), "").unwrap();
        std::fs::write(t.path().join(".env"), "").unwrap();
        let mut names = dir(t.path(), false).unwrap();
        names.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(
            names,
            vec![
                DirEntry {
                    name: "README.md".into(),
                    dir: false
                },
                DirEntry {
                    name: "src".into(),
                    dir: true
                },
            ]
        );
        assert_eq!(dir(t.path(), true).unwrap().len(), 3);
        assert!(dir(&t.path().join("missing"), false).is_none());
    }

    #[test]
    fn creating_never_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.txt");
        create_file(&f, "one").unwrap();
        assert_eq!(
            create_file(&f, "two").unwrap_err(),
            "“a.txt” already exists."
        );
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one");
        create_dir(&t.path().join("d")).unwrap();
        assert!(create_dir(&t.path().join("d")).is_err());
    }

    #[test]
    fn rename_refuses_an_existing_destination() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename(&a, &b).unwrap_err().contains("already exists"));
        let c = t.path().join("c");
        rename(&a, &c).unwrap();
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "a");
        // Case only: allowed even where the volume calls it the same name.
        rename(&c, &t.path().join("C")).unwrap();
        assert!(dir(t.path(), false).unwrap().iter().any(|e| e.name == "C"));
    }

    #[test]
    fn duplicate_names_copies_like_finder_and_copies_trees() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("notes.md");
        std::fs::write(&f, "x").unwrap();
        assert_eq!(duplicate(&f).unwrap(), t.path().join("notes copy.md"));
        assert_eq!(duplicate(&f).unwrap(), t.path().join("notes copy 2.md"));
        let dot = t.path().join(".env");
        std::fs::write(&dot, "").unwrap();
        assert_eq!(copy_name(&dot), t.path().join(".env copy"));

        let d = t.path().join("pkg");
        std::fs::create_dir_all(d.join("inner")).unwrap();
        std::fs::write(d.join("inner/f.txt"), "deep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("inner/f.txt", d.join("link")).unwrap();
        let copy = duplicate(&d).unwrap();
        assert_eq!(copy, t.path().join("pkg copy"));
        assert_eq!(
            std::fs::read_to_string(copy.join("inner/f.txt")).unwrap(),
            "deep"
        );
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_link(copy.join("link")).unwrap(),
            Path::new("inner/f.txt")
        );
    }

    #[cfg(windows)]
    #[test]
    fn trash_moves_entry_to_recycle_bin_on_windows() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("trash-me.txt");
        std::fs::write(&f, "bye").unwrap();
        trash(&f).unwrap();
        assert!(!f.exists());
        assert!(trash(&f).unwrap_err().contains("is gone"));
    }
}
