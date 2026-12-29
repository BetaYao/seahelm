//! What the left column and the Browser read of a worktree: its files, a
//! file's preview, and what in it still has to go in a PR (`changes`, which
//! the delete prompt counts). Blocking; run off the UI thread.
//!
//! Changes and file previews are seahelm-core's answers (`git.changes`,
//! `fs.read`, from `seahelm-core-git`), the same the macOS app shows:
//! committed work measured from a merged PR's head when the core's PR poll
//! knows one, else what merging HEAD into the base would change. When the
//! core does not answer, this module reads git itself, the merge alone
//! (`origin/main`, `origin/master`, `main`, `master`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Empty Excalidraw scene written by New Canvas, matching macOS's `CanvasFile.emptyScene`.
pub const EMPTY_CANVAS_SCENE: &str = "{\n  \"type\": \"excalidraw\",\n  \"version\": 2,\n  \"source\": \"seahelm\",\n  \"elements\": [],\n  \"appState\": {},\n  \"files\": {}\n}\n";

pub fn is_canvas(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".excalidraw")
}

/// One entry in a directory listing (`fs.dir` or local `read_dir`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// Join a worktree root and a `/`-separated relative path with native
/// separators (on Windows, Win32 Shell APIs like `ParseDisplayName` and
/// `SHFileOperationW` require `\` rather than `/`).
pub fn join_rel(worktree: &str, rel: &str) -> PathBuf {
    let base = if cfg!(windows) { worktree.replace('/', "\\") } else { worktree.to_string() };
    let mut p = PathBuf::from(base);
    if !rel.is_empty() {
        for part in rel.split('/').filter(|s| !s.is_empty()) {
            p.push(part);
        }
    }
    p
}

/// Validate a filename entered in New File / New Canvas / New Folder / Rename.
pub fn validate_entry_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err("Name cannot contain path separators.".into());
    }
    Ok(name.to_string())
}

/// Order directory entries: directories first, then files, case-insensitively
/// (as macOS's `FileTreeOutlineController.ordered`).
pub fn sort_entries(entries: &mut [DirEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// One directory's entries: seahelm-core's `fs.dir` when it answers, else the
/// disk directly. Dot-names are omitted unless `show_hidden`.
pub fn dir_entries(dir: &Path, show_hidden: bool) -> Vec<DirEntry> {
    let mut entries = crate::core_client::call(
        "fs.dir",
        serde_json::json!({"path": dir.to_string_lossy(), "show_hidden": show_hidden}),
    )
    .ok()
    .and_then(|v| {
        let arr = v.get("entries")?.as_array()?;
        Some(
            arr.iter()
                .filter_map(|e| {
                    let name = e.get("name")?.as_str()?.to_string();
                    if name.is_empty() {
                        return None;
                    }
                    let is_dir = e.get("dir").and_then(serde_json::Value::as_bool).unwrap_or(false);
                    Some(DirEntry { name, is_dir })
                })
                .collect::<Vec<_>>(),
        )
    })
    .unwrap_or_else(|| local_dir_entries(dir, show_hidden));
    sort_entries(&mut entries);
    entries
}

fn local_dir_entries(dir: &Path, show_hidden: bool) -> Vec<DirEntry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                return None;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some(DirEntry { name, is_dir })
        })
        .collect()
}

/// Build flattened tree rows from cached per-directory listings (`""` is the
/// worktree root), preserving empty directories.
pub fn tree_rows_from_dirs(entries: &HashMap<String, Vec<DirEntry>>, expanded: &BTreeSet<String>) -> Vec<TreeRow> {
    fn walk(
        entries: &HashMap<String, Vec<DirEntry>>,
        dir: &str,
        depth: usize,
        expanded: &BTreeSet<String>,
        out: &mut Vec<TreeRow>,
    ) {
        let Some(children) = entries.get(dir) else { return };
        for child in children {
            let path = if dir.is_empty() { child.name.clone() } else { format!("{dir}/{}", child.name) };
            let open = child.is_dir && expanded.contains(&path);
            out.push(TreeRow {
                depth,
                name: child.name.clone(),
                path: path.clone(),
                is_dir: child.is_dir,
                expanded: open,
            });
            if open {
                walk(entries, &path, depth + 1, expanded, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(entries, "", 0, expanded, &mut out);
    out
}

fn run_write(
    core: crate::core_client::WriteOutcome,
    local: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Option<String>, String> {
    use crate::core_client::WriteOutcome;
    match core {
        WriteOutcome::Done(path) => Ok(path),
        WriteOutcome::Refused(msg) => Err(msg),
        WriteOutcome::Unavailable => local(),
    }
}

fn entry_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn entry_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn create_file(path: &Path, text: &str) -> Result<(), String> {
    let core = crate::core_client::call_fs_write(
        "fs.create",
        serde_json::json!({"path": path.to_string_lossy(), "kind": "file", "text": text}),
    );
    run_write(core, || {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    format!("“{}” already exists.", entry_name(path))
                } else {
                    e.to_string()
                }
            })?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .map(|_| ())
}

pub fn create_dir(path: &Path) -> Result<(), String> {
    let core = crate::core_client::call_fs_write(
        "fs.create",
        serde_json::json!({"path": path.to_string_lossy(), "kind": "dir"}),
    );
    run_write(core, || {
        std::fs::create_dir(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                format!("“{}” already exists.", entry_name(path))
            } else {
                e.to_string()
            }
        })?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .map(|_| ())
}

pub fn rename_entry(from: &Path, to: &Path) -> Result<(), String> {
    let core = crate::core_client::call_fs_write(
        "fs.rename",
        serde_json::json!({"from": from.to_string_lossy(), "to": to.to_string_lossy()}),
    );
    run_write(core, || {
        if !entry_exists(from) {
            return Err(format!("“{}” is gone.", entry_name(from)));
        }
        let same_entry = from.parent() == to.parent()
            && entry_name(from).to_lowercase() == entry_name(to).to_lowercase();
        if entry_exists(to) && !same_entry {
            return Err(format!("“{}” already exists.", entry_name(to)));
        }
        std::fs::rename(from, to).map_err(|e| e.to_string())?;
        Ok(Some(to.to_string_lossy().into_owned()))
    })
    .map(|_| ())
}

pub fn duplicate_entry(path: &Path) -> Result<PathBuf, String> {
    let core = crate::core_client::call_fs_write(
        "fs.duplicate",
        serde_json::json!({"path": path.to_string_lossy()}),
    );
    let made = run_write(core, || {
        if !entry_exists(path) {
            return Err(format!("“{}” is gone.", entry_name(path)));
        }
        let dest = copy_name(path);
        copy_tree(path, &dest).map_err(|e| {
            let _ = remove_tree(&dest);
            e.to_string()
        })?;
        Ok(Some(dest.to_string_lossy().into_owned()))
    })?;
    Ok(made.map(PathBuf::from).unwrap_or_else(|| copy_name(path)))
}

pub fn trash_entry(path: &Path) -> Result<(), String> {
    let core = crate::core_client::call_fs_write(
        "fs.trash",
        serde_json::json!({"path": path.to_string_lossy()}),
    );
    // An older running seahelm-core on Windows may still reply "not supported"
    // before it is restarted; fall back to local Recycle Bin in that case.
    let core = match core {
        crate::core_client::WriteOutcome::Refused(msg) if cfg!(windows) && msg.contains("not supported") => {
            crate::core_client::WriteOutcome::Unavailable
        }
        other => other,
    };
    run_write(core, || local_trash(path).map(|()| None)).map(|_| ())
}

fn copy_name(path: &Path) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = entry_name(path);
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
    while entry_exists(&candidate) {
        candidate = named(format!("copy {n}"));
        n += 1;
    }
    candidate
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

#[cfg(windows)]
fn local_trash(path: &Path) -> Result<(), String> {
    if !entry_exists(path) {
        return Err(format!("“{}” is gone.", entry_name(path)));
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
        return Err(format!("could not move “{}” to Recycle Bin (error {rc})", entry_name(path)));
    }
    Ok(())
}

#[cfg(not(windows))]
fn local_trash(path: &Path) -> Result<(), String> {
    if !entry_exists(path) {
        return Err(format!("“{}” is gone.", entry_name(path)));
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("osascript")
            .args(["-e", "on run argv", "-e", "tell application \"Finder\" to delete POSIX file (item 1 of argv)", "-e", "end run", "--"])
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if status.status.success() {
            return Ok(());
        }
        return Err(String::from_utf8_lossy(&status.stderr).trim().to_string());
    }
    #[cfg(not(target_os = "macos"))]
    Err(format!("moving “{}” to the trash is not supported on this system", entry_name(path)))
}

/// Trunk names tried, in order, when picking what to compare against.
const BASES: &[&str] = &["origin/main", "origin/master", "main", "master"];
/// Maximum UTF-8 file size opened into the Browser's editable text view (2 MB,
/// matching `seahelm-core`'s `MAX_PREVIEW_TEXT`).
const EDIT_MAX_BYTES: usize = 2 * 1024 * 1024;

fn git_raw(path: &str, args: &[&str]) -> Option<(i32, Vec<u8>)> {
    let mut cmd = crate::platform::command("git");
    cmd.arg("-C").arg(path).args(args);
    let out = cmd.output().ok()?;
    Some((out.status.code().unwrap_or(-1), out.stdout))
}

fn git(path: &str, args: &[&str]) -> Option<Vec<u8>> {
    git_raw(path, args).and_then(|(code, out)| (code == 0).then_some(out))
}

/// Every file git would show: tracked, and untracked but not ignored.
/// Sorted, `/`-separated, relative to the worktree.
#[cfg(test)]
pub fn files(path: &str) -> Vec<String> {
    let out = git(path, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).unwrap_or_default();
    let set: BTreeSet<String> = split_z(&out).into_iter().collect();
    set.into_iter().collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Edited since HEAD (staged or not), or untracked.
    Uncommitted,
    /// Committed, and not in the base yet.
    Committed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// Where a rename came from.
    pub old_path: Option<String>,
    /// `M`, `A`, `D`, `R`, or `?` for untracked.
    pub status: char,
    pub stage: Stage,
    /// Lines added and removed; None for a binary file.
    pub added: Option<u64>,
    pub removed: Option<u64>,
    /// Merging into the base conflicts here.
    pub conflicted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The ref committed work is measured against (`origin/main`), if any.
    pub base: Option<String>,
    /// The merged PR committed work is measured from (the core's answer).
    pub merged_pr: Option<u64>,
    pub files: Vec<Change>,
}

impl Changes {
    pub fn uncommitted(&self) -> impl Iterator<Item = &Change> {
        self.files.iter().filter(|c| c.stage == Stage::Uncommitted)
    }

    pub fn committed(&self) -> impl Iterator<Item = &Change> {
        self.files.iter().filter(|c| c.stage == Stage::Committed)
    }
}

pub fn base_ref(path: &str) -> Option<String> {
    BASES.iter().find(|r| git(path, &["rev-parse", "--verify", "--quiet", r]).is_some()).map(|r| r.to_string())
}

/// git over a big branch can take seconds on the core's side.
const CORE_GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Uncommitted work, then committed work the base lacks: the core's answer,
/// else read here.
pub fn changes(path: &str) -> Changes {
    crate::core_client::call_slow("git.changes", serde_json::json!({"worktree_path": path, "line_counts": true}), CORE_GIT_TIMEOUT)
        .ok()
        .and_then(|v| changes_from_core(&v))
        .unwrap_or_else(|| local_changes(path))
}

/// `git.changes` as this panel's `Changes`: staged, unstaged and untracked
/// are all uncommitted here, an untracked file's status `?`.
pub fn changes_from_core(v: &serde_json::Value) -> Option<Changes> {
    use serde_json::Value;
    let basis = v.get("basis")?;
    let base = basis.get("base_ref").and_then(Value::as_str).map(str::to_string);
    let merged_pr = basis.get("pr").and_then(|p| p.get("number")).and_then(Value::as_u64);
    let conflicted: BTreeSet<&str> = v.get("conflicted_paths").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let counts = v.get("line_counts");
    let files = v
        .get("files")?
        .as_array()?
        .iter()
        .filter_map(|f| {
            let path = f.get("path")?.as_str()?.to_string();
            let stage_raw = f.get("stage")?.as_str()?;
            let stage = if stage_raw == "committed" { Stage::Committed } else { Stage::Uncommitted };
            let status = if stage_raw == "untracked" { '?' } else { f.get("status").and_then(Value::as_str).and_then(|s| s.chars().next()).unwrap_or('M') };
            let lines = counts.and_then(|c| c.get(&path)).and_then(Value::as_array);
            let n = |i: usize| lines.and_then(|l| l.get(i)).and_then(Value::as_u64);
            Some(Change {
                conflicted: stage == Stage::Committed && conflicted.contains(path.as_str()),
                old_path: f.get("old_path").and_then(Value::as_str).map(str::to_string),
                added: n(0),
                removed: n(1),
                path,
                status,
                stage,
            })
        })
        .collect();
    Some(Changes { base, merged_pr, files })
}

/// Uncommitted work, then committed work the base lacks, read here; a file
/// with uncommitted edits is listed once, as uncommitted (it has to be
/// committed before it can go anywhere).
fn local_changes(path: &str) -> Changes {
    let has_head = git(path, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some();
    let mut files = if has_head { diff_changes(path, &["HEAD"], Stage::Uncommitted) } else { Vec::new() };
    let known: BTreeSet<String> = files.iter().map(|c| c.path.clone()).collect();
    let untracked = git(path, &["ls-files", "-z", "--others", "--exclude-standard"]).unwrap_or_default();
    for p in split_z(&untracked) {
        if !known.contains(&p) {
            let added = std::fs::read(Path::new(path).join(&p)).ok().and_then(|b| (!is_binary(&b)).then(|| line_count(&b)));
            files.push(Change { path: p, old_path: None, status: '?', stage: Stage::Uncommitted, added, removed: added.map(|_| 0), conflicted: false });
        }
    }
    let base = if has_head { base_ref(path) } else { None };
    if let Some(base) = &base {
        if let Some((tree, conflicted)) = git_raw(path, &["merge-tree", "--write-tree", "-z", "--name-only", "--no-messages", base, "HEAD"])
            .and_then(|(code, out)| parse_merge_tree(&out, code))
        {
            let mine: BTreeSet<String> = files.iter().flat_map(|c| [Some(c.path.clone()), c.old_path.clone()]).flatten().collect();
            for mut c in diff_changes(path, &[base.as_str(), tree.as_str()], Stage::Committed) {
                if mine.contains(&c.path) {
                    continue;
                }
                c.conflicted = conflicted.contains(&c.path);
                files.push(c);
            }
        }
    }
    Changes { base, merged_pr: None, files }
}

/// `git diff <revs>`, as changes: status from `--name-status`, line counts
/// from `--numstat`.
fn diff_changes(path: &str, revs: &[&str], stage: Stage) -> Vec<Change> {
    let run = |kind: &str| {
        let mut args = vec!["diff", kind, "-z", "-M"];
        args.extend_from_slice(revs);
        git(path, &args).unwrap_or_default()
    };
    let mut out = parse_name_status(&run("--name-status"), stage);
    let counts = parse_numstat(&run("--numstat"));
    for c in &mut out {
        if let Some((a, r)) = counts.iter().find(|(p, _)| *p == c.path).map(|(_, n)| *n) {
            c.added = a;
            c.removed = r;
        }
    }
    out
}

fn split_z(b: &[u8]) -> Vec<String> {
    b.split(|c| *c == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

/// `--name-status -z`: `M\0path\0`, `R100\0old\0new\0`.
fn parse_name_status(b: &[u8], stage: Stage) -> Vec<Change> {
    let fields = split_z(b);
    let mut out = Vec::new();
    let mut i = 0;
    while i < fields.len() {
        let status = fields[i].chars().next().unwrap_or('M');
        let renamed = matches!(status, 'R' | 'C');
        let (old_path, path) = if renamed {
            (fields.get(i + 1).cloned(), fields.get(i + 2).cloned())
        } else {
            (None, fields.get(i + 1).cloned())
        };
        i += if renamed { 3 } else { 2 };
        let Some(path) = path else { break };
        out.push(Change { path, old_path, status: if status == 'C' { 'A' } else { status }, stage, added: None, removed: None, conflicted: false });
    }
    out
}

/// Lines added and removed; None for a binary file.
type LineCounts = (Option<u64>, Option<u64>);

/// `--numstat -z`: `a\tr\tpath\0`, or `a\tr\t\0old\0new\0` for a rename;
/// `-\t-` for a binary file. (path, (added, removed)).
fn parse_numstat(b: &[u8]) -> Vec<(String, LineCounts)> {
    let fields = split_z(b);
    let mut out = Vec::new();
    let mut i = 0;
    while i < fields.len() {
        let mut parts = fields[i].splitn(3, '\t');
        let a = parts.next().and_then(|n| n.parse().ok());
        let r = parts.next().and_then(|n| n.parse().ok());
        let rest = parts.next().unwrap_or("");
        if rest.is_empty() {
            // A rename: the new path is two fields on.
            if let Some(p) = fields.get(i + 2) {
                out.push((p.clone(), (a, r)));
            }
            i += 3;
        } else {
            out.push((rest.to_string(), (a, r)));
            i += 1;
        }
    }
    out
}

/// Exit 0 is a clean merge and 1 a conflicted one: the tree id, then each
/// conflicted path. Anything else (git older than 2.38) is None.
fn parse_merge_tree(b: &[u8], code: i32) -> Option<(String, BTreeSet<String>)> {
    if code != 0 && code != 1 {
        return None;
    }
    let mut fields = split_z(b).into_iter();
    let tree = fields.next()?.trim().to_string();
    if tree.is_empty() {
        return None;
    }
    let conflicted = if code == 1 { fields.collect() } else { BTreeSet::new() };
    Some((tree, conflicted))
}

fn is_binary(b: &[u8]) -> bool {
    b.iter().take(8000).any(|c| *c == 0)
}

fn line_count(b: &[u8]) -> u64 {
    let n = b.iter().filter(|c| **c == b'\n').count() as u64;
    if b.last().is_some_and(|c| *c != b'\n') { n + 1 } else { n }
}

pub type FileStamp = (std::time::SystemTime, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedText {
    /// UTF-8 contents normalized to `\n` line endings for editing.
    pub text: String,
    /// True when the file on disk uses `\r\n` line endings.
    pub crlf: bool,
    pub stamp: Option<FileStamp>,
}

/// What the Browser loads for a file tab: an editable UTF-8 text buffer, or a
/// read-only status note (binary, directory, missing, oversized).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadedFile {
    Editable(LoadedText),
    Note(String),
}

pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(path).ok()?;
    if m.is_dir() {
        return None;
    }
    Some((m.modified().ok()?, m.len()))
}

fn normalize_newlines(raw: &str) -> (String, bool) {
    let crlf = raw.contains("\r\n");
    let text = if raw.contains('\r') {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.to_string()
    };
    (text, crlf)
}

/// Read a worktree file for the Browser editor: `seahelm-core`'s `fs.read`
/// when available, else local disk. Preserves exact tabs and trailing newlines
/// while normalizing CRLF to LF in memory (recording `crlf` for save).
pub fn load_file(worktree: &str, rel: &str) -> LoadedFile {
    let p = join_rel(worktree, rel);
    let stamp = file_stamp(&p);
    let read = crate::core_client::call(
        "fs.read",
        serde_json::json!({"path": p.to_string_lossy(), "max_bytes": EDIT_MAX_BYTES}),
    );
    if let Ok(v) = read {
        let size = v.get("size").and_then(serde_json::Value::as_u64).unwrap_or(0);
        match v.get("kind").and_then(serde_json::Value::as_str) {
            Some("text") => {
                let raw = v.get("text").and_then(serde_json::Value::as_str).unwrap_or("");
                let (text, crlf) = normalize_newlines(raw);
                return LoadedFile::Editable(LoadedText { text, crlf, stamp });
            }
            Some("binary") => return LoadedFile::Note(format!("Binary file, {}", human_size(size))),
            Some("too_large") => return LoadedFile::Note(format!("Too large to edit, {}", human_size(size))),
            _ => {}
        }
    }
    let Ok(meta) = std::fs::metadata(&p) else { return LoadedFile::Note("Not on disk".into()) };
    if meta.is_dir() {
        return LoadedFile::Note("A directory".into());
    }
    if meta.len() > EDIT_MAX_BYTES as u64 {
        return LoadedFile::Note(format!("Too large to edit, {}", human_size(meta.len())));
    }
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) => return LoadedFile::Note(format!("Cannot read it: {e}")),
    };
    if is_binary(&bytes) {
        return LoadedFile::Note(format!("Binary file, {}", human_size(meta.len())));
    }
    match String::from_utf8(bytes) {
        Ok(raw) => {
            let (text, crlf) = normalize_newlines(&raw);
            LoadedFile::Editable(LoadedText { text, crlf, stamp })
        }
        Err(_) => LoadedFile::Note("Cannot edit non-UTF-8 file".into()),
    }
}

/// Read the current on-disk UTF-8 text (normalized to `\n`) for external
/// modification checks.
pub fn read_disk_text(worktree: &str, rel: &str) -> Option<LoadedText> {
    match load_file(worktree, rel) {
        LoadedFile::Editable(t) => Some(t),
        LoadedFile::Note(_) => None,
    }
}

/// Persist `text` (`\n`-normalized) back to `worktree/rel`, restoring `\r\n`
/// when `crlf` is set, and return the updated `FileStamp`.
pub fn save_file(worktree: &str, rel: &str, text: &str, crlf: bool) -> Result<Option<FileStamp>, String> {
    let p = join_rel(worktree, rel);
    let normalized = if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_string()
    };
    let encoded = if crlf {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    };
    std::fs::write(&p, encoded.as_bytes()).map_err(|e| e.to_string())?;
    Ok(file_stamp(&p))
}

/// Open `path` in the OS default application (matching macOS
/// `BrowserPaneView.openInDefaultApp`). Returns `false` if no default handler
/// launched so the caller can reveal the file in Finder / Explorer instead.
pub fn open_in_default_app(path: &Path) -> bool {
    if !entry_exists(path) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }
        const SW_SHOWNORMAL: i32 = 1;
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let raw = path.to_string_lossy();
        let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('/', "\\");
        let file: Vec<u16> = clean.encode_utf16().chain([0]).collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        return rc > 32;
    }
    #[cfg(target_os = "macos")]
    {
        return crate::platform::command("open")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success());
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        return crate::platform::command("xdg-open").arg(path).spawn().is_ok();
    }
}

fn human_size(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.0} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / 1024.0 / 1024.0),
    }
}

/// One row of the file tree as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub depth: usize,
    pub name: String,
    /// The file's path, or the directory's (no trailing `/`).
    pub path: String,
    pub is_dir: bool,
    pub expanded: bool,
}

/// The rows the tree shows for `files` (sorted, `/`-separated) with the
/// directories in `expanded` open: directories before files at each level,
/// both by name.
#[cfg(test)]
pub fn tree_rows(files: &[String], expanded: &BTreeSet<String>) -> Vec<TreeRow> {
    #[derive(Default)]
    struct Node {
        dirs: std::collections::BTreeMap<String, Node>,
        files: Vec<String>,
    }
    let mut root = Node::default();
    for f in files {
        let mut node = &mut root;
        let mut parts: Vec<&str> = f.split('/').collect();
        let Some(name) = parts.pop() else { continue };
        for d in parts {
            node = node.dirs.entry(d.to_string()).or_default();
        }
        node.files.push(name.to_string());
    }
    fn walk(node: &Node, prefix: &str, depth: usize, expanded: &BTreeSet<String>, out: &mut Vec<TreeRow>) {
        for (name, child) in &node.dirs {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let open = expanded.contains(&path);
            out.push(TreeRow { depth, name: name.clone(), path: path.clone(), is_dir: true, expanded: open });
            if open {
                walk(child, &path, depth + 1, expanded, out);
            }
        }
        let mut names = node.files.clone();
        names.sort();
        for name in names {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            out.push(TreeRow { depth, name, path, is_dir: false, expanded: false });
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, expanded, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The core's `git.changes`, as this panel lists it.
    #[test]
    fn reads_the_cores_changes() {
        let v = serde_json::json!({
            "basis": {"kind": "since_merged_pr", "base_ref": "origin/main", "pr": {"number": 42, "head_sha": "abc"}},
            "files": [
                {"path": "draft.txt", "status": "A", "stage": "untracked"},
                {"path": "a.rs", "status": "M", "stage": "staged"},
                {"path": "new.rs", "old_path": "old.rs", "status": "R", "stage": "committed"}
            ],
            "total_count": 3,
            "conflicted_paths": ["new.rs"],
            "line_counts": {"draft.txt": [3, 0], "a.rs": null, "new.rs": [5, 2]}
        });
        let c = changes_from_core(&v).unwrap();
        assert_eq!(c.base.as_deref(), Some("origin/main"));
        assert_eq!(c.merged_pr, Some(42));
        assert_eq!(c.files[0], Change { path: "draft.txt".into(), old_path: None, status: '?', stage: Stage::Uncommitted, added: Some(3), removed: Some(0), conflicted: false });
        assert_eq!((c.files[1].stage, c.files[1].added), (Stage::Uncommitted, None), "a binary or unmeasured file has no counts");
        assert_eq!(c.files[2].old_path.as_deref(), Some("old.rs"));
        assert!(c.files[2].conflicted);
        assert_eq!(c.committed().count(), 1);
        assert!(changes_from_core(&serde_json::json!({"files": []})).is_none(), "no basis: read it here instead");
    }

    fn z(parts: &[&str]) -> Vec<u8> {
        let mut v = Vec::new();
        for p in parts {
            v.extend_from_slice(p.as_bytes());
            v.push(0);
        }
        v
    }

    #[test]
    fn name_status_reads_renames_and_plain_changes() {
        let c = parse_name_status(&z(&["M", "a.rs", "R087", "old.rs", "new.rs", "D", "gone.rs"]), Stage::Committed);
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].status, c[0].path.as_str()), ('M', "a.rs"));
        assert_eq!((c[1].status, c[1].path.as_str(), c[1].old_path.as_deref()), ('R', "new.rs", Some("old.rs")));
        assert_eq!((c[2].status, c[2].path.as_str()), ('D', "gone.rs"));
    }

    #[test]
    fn numstat_reads_counts_renames_and_binaries() {
        let n = parse_numstat(&z(&["3\t1\ta.rs", "5\t0\t", "old.rs", "new.rs", "-\t-\timg.png"]));
        assert_eq!(n[0], ("a.rs".into(), (Some(3), Some(1))));
        assert_eq!(n[1], ("new.rs".into(), (Some(5), Some(0))));
        assert_eq!(n[2], ("img.png".into(), (None, None)));
    }

    #[test]
    fn merge_tree_output() {
        assert_eq!(parse_merge_tree(&z(&["abc123"]), 0), Some(("abc123".into(), BTreeSet::new())));
        let (tree, conflicted) = parse_merge_tree(&z(&["def456", "x.rs", "y.rs"]), 1).unwrap();
        assert_eq!(tree, "def456");
        assert!(conflicted.contains("x.rs") && conflicted.contains("y.rs"));
        assert_eq!(parse_merge_tree(b"usage: ...", 129), None);
    }

    #[test]
    fn tree_rows_open_only_expanded_directories() {
        let files: Vec<String> = ["README.md", "src/main.rs", "src/ui/view.rs", "Cargo.toml"].iter().map(|s| s.to_string()).collect();
        let closed = tree_rows(&files, &BTreeSet::new());
        assert_eq!(closed.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["src", "Cargo.toml", "README.md"]);
        let open: BTreeSet<String> = ["src".to_string()].into();
        let rows = tree_rows(&files, &open);
        assert_eq!(rows.iter().map(|r| (r.depth, r.name.as_str())).collect::<Vec<_>>(), [(0, "src"), (1, "ui"), (1, "main.rs"), (0, "Cargo.toml"), (0, "README.md")]);
        assert!(rows[0].expanded && !rows[1].expanded);
        assert_eq!(rows[2].path, "src/main.rs");
    }

    #[test]
    fn lines_are_counted_with_or_without_a_final_newline() {
        assert_eq!(line_count(b"a\nb\n"), 2);
        assert_eq!(line_count(b"a\nb"), 2);
        assert_eq!(line_count(b""), 0);
        assert!(is_binary(b"\x89PNG\0\0"));
    }

    /// A real repository: uncommitted, untracked, committed-not-in-base, and
    /// work already in the base (which must not be listed).
    #[test]
    fn changes_in_a_scratch_repository() {
        let dir = std::env::temp_dir().join(format!("sh-gpui-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let sh = |args: &[&str]| assert!(git_raw(d, args).is_some_and(|(c, _)| c == 0), "git {args:?}");
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.email", "t@t"]);
        sh(&["config", "user.name", "t"]);
        std::fs::write(dir.join("base.txt"), "one\n").unwrap();
        std::fs::write(dir.join("shared.txt"), "same\n").unwrap();
        sh(&["add", "."]);
        sh(&["commit", "-qm", "base"]);
        sh(&["switch", "-qc", "task/x"]);
        std::fs::write(dir.join("feature.txt"), "a\nb\n").unwrap();
        sh(&["add", "feature.txt"]);
        sh(&["commit", "-qm", "feature"]);
        // The same change made on main as well (as a squash merge would):
        // merging adds nothing for it.
        std::fs::write(dir.join("shared.txt"), "same\nmore\n").unwrap();
        sh(&["commit", "-qam", "shared on branch"]);
        sh(&["switch", "-q", "main"]);
        std::fs::write(dir.join("shared.txt"), "same\nmore\n").unwrap();
        sh(&["commit", "-qam", "shared on main"]);
        sh(&["switch", "-q", "task/x"]);
        std::fs::write(dir.join("base.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();

        let c = changes(d);
        assert_eq!(c.base.as_deref(), Some("main"));
        let un: Vec<(&str, char)> = c.uncommitted().map(|f| (f.path.as_str(), f.status)).collect();
        assert_eq!(un, [("base.txt", 'M'), ("new.txt", '?')]);
        let co: Vec<&str> = c.committed().map(|f| f.path.as_str()).collect();
        assert_eq!(co, ["feature.txt"], "shared.txt is already in main");
        let feat = c.committed().next().unwrap();
        assert_eq!((feat.added, feat.removed), (Some(2), Some(0)));
        assert_eq!(files(d), ["base.txt", "feature.txt", "new.txt", "shared.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_tree_includes_empty_dirs_and_respects_hidden() {
        let dir = std::env::temp_dir().join(format!("sh-gpui-fs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("empty-dir")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        std::fs::write(dir.join(".env"), "").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();

        let mut root_no_hidden = local_dir_entries(&dir, false);
        sort_entries(&mut root_no_hidden);
        assert_eq!(
            root_no_hidden.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(),
            [("empty-dir", true), ("src", true), ("README.md", false)]
        );
        let mut root_with_hidden = local_dir_entries(&dir, true);
        sort_entries(&mut root_with_hidden);
        assert!(root_with_hidden.iter().any(|e| e.name == ".env"));

        let mut map = HashMap::new();
        map.insert(String::new(), root_no_hidden);
        map.insert("src".into(), local_dir_entries(&dir.join("src"), false));
        let expanded: BTreeSet<String> = ["src".to_string()].into();
        let rows = tree_rows_from_dirs(&map, &expanded);
        assert_eq!(
            rows.iter().map(|r| (r.depth, r.path.as_str(), r.is_dir)).collect::<Vec<_>>(),
            [(0, "empty-dir", true), (0, "src", true), (1, "src/lib.rs", false), (0, "README.md", false)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_entry_name_rejects_separators_and_blanks() {
        assert_eq!(validate_entry_name("  hello.txt "), Ok("hello.txt".into()));
        assert!(validate_entry_name("   ").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name(r"a\b").is_err());
        assert!(is_canvas("sketch.EXCALIDRAW"));
        assert!(!is_canvas("sketch.txt"));
    }

    #[test]
    fn local_crud_creates_renames_duplicates_and_trashes() {
        let dir = std::env::temp_dir().join(format!("sh-gpui-crud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let f = dir.join("note.txt");
        create_file(&f, "hello").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello");
        assert!(create_file(&f, "dup").is_err());

        let dup = duplicate_entry(&f).unwrap();
        assert_eq!(dup, dir.join("note copy.txt"));
        assert_eq!(std::fs::read_to_string(&dup).unwrap(), "hello");

        let renamed = dir.join("renamed.txt");
        rename_entry(&dup, &renamed).unwrap();
        assert!(!dup.exists() && renamed.exists());

        let sub = dir.join("sub");
        create_dir(&sub).unwrap();
        assert!(sub.is_dir());

        #[cfg(windows)]
        {
            trash_entry(&renamed).unwrap();
            assert!(!renamed.exists());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_and_save_file_preserve_line_endings_and_tabs() {
        let dir = std::env::temp_dir().join(format!("sh-gpui-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wt = dir.to_str().unwrap();

        std::fs::write(dir.join("win.ps1"), "Write-Host\t\"你好\"\r\nexit 0\r\n").unwrap();
        let LoadedFile::Editable(loaded) = load_file(wt, "win.ps1") else {
            panic!("expected editable file");
        };
        assert!(loaded.crlf);
        assert_eq!(loaded.text, "Write-Host\t\"你好\"\nexit 0\n");

        save_file(wt, "win.ps1", "Write-Host\t\"已修改\"\nexit 0\n", loaded.crlf).unwrap();
        assert_eq!(
            std::fs::read(dir.join("win.ps1")).unwrap(),
            "Write-Host\t\"已修改\"\r\nexit 0\r\n".as_bytes()
        );

        std::fs::write(dir.join("unix.sh"), "echo\tok\n").unwrap();
        let LoadedFile::Editable(lf) = load_file(wt, "unix.sh") else {
            panic!("expected editable unix file");
        };
        assert!(!lf.crlf);
        save_file(wt, "unix.sh", "echo\tdone\n", lf.crlf).unwrap();
        assert_eq!(std::fs::read(dir.join("unix.sh")).unwrap(), b"echo\tdone\n");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
