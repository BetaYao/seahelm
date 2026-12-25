//! Antigravity CLI (`agy`) asks "Do you trust the contents of this project?"
//! the first time it starts in a directory, and stores trusted paths in
//! `~/.gemini/antigravity-cli/settings.json` (`trustedWorkspaces`). Unlike
//! Claude Code, Antigravity does not inherit trust from a git repository's
//! main checkout to sibling worktrees (`<repo>-worktrees/<branch>`), so every
//! new worktree blocks on the trust prompt unless seahelm marks it trusted.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// `~/.gemini/antigravity-cli/settings.json` (`%USERPROFILE%` on Windows).
pub fn settings_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".gemini").join("antigravity-cli").join("settings.json"))
}

/// Mark `dir` trusted in `~/.gemini/antigravity-cli/settings.json`, logging a
/// failure. No-op when `~/.gemini/antigravity-cli` does not exist (Antigravity
/// is not installed/configured on this machine).
pub fn trust(dir: &Path) {
    let Some(file) = settings_path() else { return };
    if let Err(e) = trust_in(&file, dir) {
        eprintln!("seahelm-core: could not mark {} trusted for Antigravity: {e}", dir.display());
    }
}

/// If `source_repo` (or one of its ancestors) is already trusted in
/// `~/.gemini/antigravity-cli/settings.json`, also mark `worktree` trusted.
/// No-op when `settings.json` does not exist or `source_repo` is not trusted.
pub fn inherit_trust(source_repo: &Path, worktree: &Path) {
    let Some(file) = settings_path() else { return };
    if let Err(e) = inherit_trust_in(&file, source_repo, worktree) {
        eprintln!(
            "seahelm-core: could not inherit Antigravity trust from {} to {}: {e}",
            source_repo.display(),
            worktree.display()
        );
    }
}

/// Mark `dir` trusted in `file` (`trustedWorkspaces`), keeping every other key
/// as it is. Nothing is written when `dir` is already listed or `file`'s
/// parent directory does not exist.
pub fn trust_in(file: &Path, dir: &Path) -> Result<(), String> {
    let (mut v, existed) = match std::fs::read_to_string(file) {
        Ok(text) => (serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())?, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !file.parent().is_some_and(Path::is_dir) {
                return Ok(());
            }
            (json!({}), false)
        }
        Err(e) => return Err(e.to_string()),
    };
    let Some(root) = v.as_object_mut() else {
        return Err("not a JSON object".into());
    };
    let entry = normalize_for_storage(dir);
    if entry.is_empty() {
        return Ok(());
    }
    let list = root.entry("trustedWorkspaces").or_insert_with(|| json!([]));
    let Some(arr) = list.as_array_mut() else {
        return Err("trustedWorkspaces is not an array".into());
    };
    let candidates = path_variants(dir);
    if arr.iter().filter_map(Value::as_str).any(|s| candidates.iter().any(|c| same_path(s, c))) {
        return Ok(());
    }
    arr.push(Value::String(entry));
    write_atomic(file, &v, existed)
}

/// Mark `worktree` trusted in `file` when `source_repo` (or any of its
/// ancestors) is already listed in `trustedWorkspaces`.
pub fn inherit_trust_in(file: &Path, source_repo: &Path, worktree: &Path) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Ok(()) };
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let Some(arr) = v.get("trustedWorkspaces").and_then(Value::as_array) else { return Ok(()) };
    let source_variants = path_variants(source_repo);
    let source_trusted = arr
        .iter()
        .filter_map(Value::as_str)
        .any(|trusted| source_variants.iter().any(|s| path_contains(trusted, s)));
    if !source_trusted {
        return Ok(());
    }
    trust_in(file, worktree)
}

fn write_atomic(file: &Path, v: &Value, existed: bool) -> Result<(), String> {
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = file.with_extension(format!("json.seahelm-{}", std::process::id()));
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if existed {
            if let Ok(meta) = std::fs::metadata(file) {
                let _ = std::fs::set_permissions(&tmp, meta.permissions());
            }
        } else {
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    let _ = existed;
    if let Err(e) = std::fs::rename(&tmp, file) {
        // Windows rename refuses to overwrite an existing destination.
        if cfg!(windows) && file.exists() {
            let write_res = std::fs::write(file, &body);
            let _ = std::fs::remove_file(&tmp);
            return write_res.map_err(|err| err.to_string());
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

/// Path string as stored in `trustedWorkspaces`: resolved where possible,
/// without a trailing separator or Windows `\\?\` verbatim prefix.
fn normalize_for_storage(dir: &Path) -> String {
    let resolved = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    strip_verbatim_and_trailing(&resolved.to_string_lossy())
}

fn path_variants(dir: &Path) -> Vec<String> {
    let mut out = vec![strip_verbatim_and_trailing(&dir.to_string_lossy())];
    if let Ok(canon) = dir.canonicalize() {
        let c = strip_verbatim_and_trailing(&canon.to_string_lossy());
        if !out.iter().any(|x| same_path(x, &c)) {
            out.push(c);
        }
    }
    out
}

fn strip_verbatim_and_trailing(s: &str) -> String {
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    let mut out = s.to_string();
    while out.len() > 1
        && (out.ends_with('/') || (cfg!(windows) && out.ends_with('\\') && !out.ends_with(":\\")))
    {
        out.pop();
    }
    out
}

fn same_path(a: &str, b: &str) -> bool {
    let a = strip_verbatim_and_trailing(a);
    let b = strip_verbatim_and_trailing(b);
    if cfg!(windows) {
        a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"))
    } else {
        a == b
    }
}

fn path_contains(dir: &str, path: &str) -> bool {
    let d = strip_verbatim_and_trailing(dir);
    let p = strip_verbatim_and_trailing(path);
    if cfg!(windows) {
        let d = d.replace('\\', "/");
        let p = p.replace('\\', "/");
        p.eq_ignore_ascii_case(&d)
            || (p.len() > d.len()
                && p.is_char_boundary(d.len())
                && p[..d.len()].eq_ignore_ascii_case(&d)
                && p[d.len()..].starts_with('/'))
    } else {
        p == d || (p.len() > d.len() && p.starts_with(&d) && p[d.len()..].starts_with('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_in_adds_workspace_preserving_other_settings_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        let wt = tmp.path().join("repo-worktrees").join("task-1");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(
            &file,
            r#"{"model":"Gemini Neon (High)","trustedWorkspaces":["/existing"]}"#,
        )
        .unwrap();

        trust_in(&file, &wt).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["model"], "Gemini Neon (High)");
        let arr = v["trustedWorkspaces"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0], "/existing");
        assert_eq!(arr[1], normalize_for_storage(&wt));

        // Second call is a no-op (no duplicates).
        trust_in(&file, &wt).unwrap();
        let v2: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v2["trustedWorkspaces"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn trust_in_skips_when_antigravity_dir_is_absent_and_creates_when_present() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();

        let missing_dir_file = tmp.path().join("no-agy").join("settings.json");
        trust_in(&missing_dir_file, &wt).unwrap();
        assert!(!missing_dir_file.exists());

        let agy_dir = tmp.path().join("antigravity-cli");
        std::fs::create_dir_all(&agy_dir).unwrap();
        let file = agy_dir.join("settings.json");
        trust_in(&file, &wt).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["trustedWorkspaces"], json!([normalize_for_storage(&wt)]));
    }

    #[test]
    fn inherit_trust_propagates_from_trusted_repo_only() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("saas-mono");
        let untrusted = tmp.path().join("other-repo");
        let wt = tmp.path().join("saas-mono-worktrees").join("task-1");
        let wt2 = tmp.path().join("other-repo-worktrees").join("task-2");
        for d in [&repo, &untrusted, &wt, &wt2] {
            std::fs::create_dir_all(d).unwrap();
        }
        let file = tmp.path().join("settings.json");
        std::fs::write(
            &file,
            json!({"trustedWorkspaces": [normalize_for_storage(&repo)]}).to_string(),
        )
        .unwrap();

        inherit_trust_in(&file, &untrusted, &wt2).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["trustedWorkspaces"].as_array().unwrap().len(), 1);

        inherit_trust_in(&file, &repo, &wt).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let arr = v["trustedWorkspaces"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[1], normalize_for_storage(&wt));
    }
}
