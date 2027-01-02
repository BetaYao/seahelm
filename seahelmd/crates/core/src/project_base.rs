//! Per-project default base branch (`project_base_branches` in
//! `~/.config/seahelm/config.json`) and unified base-branch resolution for
//! worktree creation, git diff/stats, PR lookup skipping, and First Mate facts.

use std::collections::HashMap;
use std::path::Path;

use seahelm_core_git::changes;
use serde_json::Value;

/// Normalize a filesystem path for dictionary lookup across slash styles and
/// trailing slashes (case-insensitive on Windows).
fn normalize_path_key(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    let stripped = if trimmed.len() > 1 {
        trimmed.trim_end_matches('/')
    } else {
        trimmed.as_str()
    };
    if cfg!(windows) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_string()
    }
}

/// Strip an optional `origin/` prefix from a branch name.
pub fn strip_origin(branch: &str) -> &str {
    branch.trim().strip_prefix("origin/").unwrap_or(branch.trim())
}

/// Read the explicitly configured default base branch for `repo_path` from a
/// specific `config.json` path (pure seam for unit tests).
pub fn configured_base_from(config_path: &Path, repo_path: &str) -> Option<String> {
    let text = std::fs::read_to_string(config_path).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    let map = root.get("project_base_branches")?.as_object()?;
    let want = normalize_path_key(repo_path);
    if want.is_empty() {
        return None;
    }
    let want_canon = std::fs::canonicalize(repo_path)
        .ok()
        .map(|p| normalize_path_key(&p.to_string_lossy()));

    for (k, v) in map {
        let Some(branch) = v.as_str().map(strip_origin).filter(|b| !b.is_empty()) else {
            continue;
        };
        let norm_k = normalize_path_key(k);
        if norm_k == want {
            return Some(branch.to_string());
        }
        if let Some(ref wc) = want_canon {
            if norm_k == *wc {
                return Some(branch.to_string());
            }
            if let Ok(kc) = std::fs::canonicalize(k) {
                if normalize_path_key(&kc.to_string_lossy()) == *wc {
                    return Some(branch.to_string());
                }
            }
        }
    }
    None
}

/// Read the configured default base branch for a repo or any of its worktrees
/// from `~/.config/seahelm/config.json`.
pub fn configured_base(worktree_or_repo: &str) -> Option<String> {
    let trimmed = worktree_or_repo.trim();
    if trimmed.is_empty() {
        return None;
    }
    let config_path = crate::rpc::config_dir().join("config.json");
    if let Some(found) = configured_base_from(&config_path, trimmed) {
        return Some(found);
    }
    let main = crate::first_mate::routing::main_repo(trimmed);
    if !main.is_empty() && main != trimmed {
        return configured_base_from(&config_path, &main);
    }
    None
}

/// Resolve `(base_branch_name, git_start_ref)` for creating a new worktree in
/// `repo`:
/// 1. Explicit `project_base_branches[repo]` in `config.json` (when it exists)
/// 2. Remote `origin/HEAD` branch (when it exists)
/// 3. `"main"`, then `"master"`, then first branch, then `"main"`
///
/// `git_start_ref` prefers `origin/<base>` when fresher than local `<base>`
/// (`changes::freshest_trunk`), while `base_branch_name` stays clean (`"dev"`,
/// `"main"`, etc.) for recording in `worktree-bases.json`.
pub fn resolve_creation_base(repo: &Path, branches: &[String]) -> (String, String) {
    let repo_str = repo.to_string_lossy();
    let cfg = configured_base(&repo_str);
    let origin_head = changes::origin_head_branch(&repo_str);
    resolve_creation_base_with(&repo_str, branches, cfg.as_deref(), origin_head.as_deref())
}

pub fn resolve_creation_base_with(
    repo_str: &str,
    branches: &[String],
    configured: Option<&str>,
    origin_head: Option<&str>,
) -> (String, String) {
    let has_branch = |name: &str| {
        branches.iter().any(|b| b == name)
            || changes::freshest_trunk(repo_str, name).is_some()
    };

    let base_name = configured
        .map(strip_origin)
        .filter(|b| !b.is_empty() && has_branch(b))
        .or_else(|| {
            origin_head
                .map(strip_origin)
                .filter(|b| !b.is_empty() && has_branch(b))
        })
        .or_else(|| {
            ["main", "master"]
                .into_iter()
                .find(|b| branches.iter().any(|x| x == b))
        })
        .or_else(|| branches.first().map(String::as_str))
        .unwrap_or("main")
        .to_string();

    let start_ref = changes::freshest_trunk(repo_str, &base_name)
        .unwrap_or_else(|| base_name.clone());
    (base_name, start_ref)
}

/// Record the base branch a newly created worktree was cut from into
/// `~/.config/seahelm/worktree-bases.json` (matching macOS `WorktreeBaseBranchStore`).
pub fn record_worktree_base(worktree_path: &str, base: &str) {
    let base = strip_origin(base);
    if worktree_path.trim().is_empty() || base.is_empty() {
        return;
    }
    let dir = crate::rpc::config_dir();
    let path = dir.join("worktree-bases.json");
    let _ = record_worktree_base_at(&path, worktree_path, base);
}

pub fn record_worktree_base_at(path: &Path, worktree_path: &str, base: &str) -> std::io::Result<()> {
    let mut map: HashMap<String, String> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    map.insert(worktree_path.to_string(), base.to_string());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.core-tmp");
    let body = serde_json::to_string_pretty(&map).unwrap_or_else(|_| "{}".into());
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Prioritized base refs to check for a worktree (First Mate `facts.rs`):
/// configured base (`origin/<b`, `<b>`), `origin/HEAD` branch, then `main`/`master`.
pub fn candidate_base_refs(worktree: &Path) -> Vec<String> {
    let wt_str = worktree.to_string_lossy();
    let mut names: Vec<String> = Vec::new();
    let mut push_name = |name: String| {
        let clean = strip_origin(&name).to_string();
        if !clean.is_empty() && !names.iter().any(|n| n == &clean) {
            names.push(clean);
        }
    };
    if let Some(cfg) = configured_base(&wt_str) {
        push_name(cfg);
    }
    if let Some(oh) = changes::origin_head_branch(&wt_str) {
        push_name(oh);
    }
    push_name("main".into());
    push_name("master".into());

    let mut refs = Vec::with_capacity(names.len() * 2);
    for n in &names {
        refs.push(format!("origin/{n}"));
    }
    for n in names {
        refs.push(n);
    }
    refs
}

/// Local branch names to treat as durable base in local-only repos (First Mate `facts.rs`).
pub fn candidate_local_bases(worktree: &Path) -> Vec<String> {
    let wt_str = worktree.to_string_lossy();
    let mut names: Vec<String> = Vec::new();
    let mut push_name = |name: String| {
        let clean = strip_origin(&name).to_string();
        if !clean.is_empty() && !names.iter().any(|n| n == &clean) {
            names.push(clean);
        }
    };
    if let Some(cfg) = configured_base(&wt_str) {
        push_name(cfg);
    }
    if let Some(oh) = changes::origin_head_branch(&wt_str) {
        push_name(oh);
    }
    push_name("main".into());
    push_name("master".into());
    names
}

/// Whether `branch` is a repository trunk / default branch (never looked up as
/// a feature-branch PR).
pub fn is_default_branch(worktree: &str, branch: &str) -> bool {
    if matches!(branch, "main" | "master" | "HEAD") {
        return true;
    }
    if let Some(cfg) = configured_base(worktree) {
        if cfg == branch {
            return true;
        }
    }
    if let Some(oh) = changes::origin_head_branch(worktree) {
        if oh == branch {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let st = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .expect("git");
        assert!(st.success(), "git {args:?} failed");
    }

    #[test]
    fn configured_base_matches_normalized_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("config.json");
        let repo = tmp.path().join("teamclu");
        std::fs::create_dir_all(&repo).unwrap();
        let repo_s = repo.to_string_lossy().into_owned();
        std::fs::write(
            &cfg,
            serde_json::json!({
                "project_base_branches": {
                    format!("{repo_s}/"): "origin/dev"
                }
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(configured_base_from(&cfg, &repo_s), Some("dev".into()));
        assert_eq!(configured_base_from(&cfg, "/other/repo"), None);
    }

    #[test]
    fn creation_base_prefers_configured_over_origin_head_and_main() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("teamclu");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@t"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&repo, &["branch", "dev"]);

        let branches = vec!["dev".into(), "main".into()];
        let repo_s = repo.to_string_lossy();

        assert_eq!(
            resolve_creation_base_with(&repo_s, &branches, Some("dev"), Some("main")),
            ("dev".into(), "dev".into())
        );
        assert_eq!(
            resolve_creation_base_with(&repo_s, &branches, None, Some("dev")),
            ("dev".into(), "dev".into())
        );
        assert_eq!(
            resolve_creation_base_with(&repo_s, &branches, None, None),
            ("main".into(), "main".into())
        );
    }

    #[test]
    fn record_worktree_base_preserves_existing_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("worktree-bases.json");
        record_worktree_base_at(&store, "/wt/a", "main").unwrap();
        record_worktree_base_at(&store, "/wt/b", "dev").unwrap();

        let text = std::fs::read_to_string(&store).unwrap();
        let map: HashMap<String, String> = serde_json::from_str(&text).unwrap();
        assert_eq!(map.get("/wt/a").map(String::as_str), Some("main"));
        assert_eq!(map.get("/wt/b").map(String::as_str), Some("dev"));
    }
}
