//! `git.changes`, `git.diff`, `git.stats`, `fs.list`, `fs.dir`, `fs.read`,
//! `fs.preview.read`, and the Files tree's writes (`fs.create`, `fs.rename`,
//! `fs.duplicate`, `fs.trash`): what a worktree still has to get into its
//! base, and its files, answered by the core so no client reads the disk
//! itself (`seahelm-core-git`). That is what lets a client show a worktree on
//! another machine, and what gives
//! every client the same answer: committed work is measured from a merged
//! PR's head when the core's own PR poll (`pr.rs`) knows one.
//!
//! File-tree operations stay within worktrees the core knows. `fs.preview.read`
//! is a user-facing, read-only path for previews outside worktrees. Each call
//! runs git or reads the disk on the caller's connection thread.

use crate::core::Core;
use crate::rpc::{RpcError, RpcResult};
use seahelm_core_git::{changes, files, ops, MergedHead};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const METHODS: [&str; 11] = [
    "git.changes",
    "git.diff",
    "git.stats",
    "fs.list",
    "fs.dir",
    "fs.read",
    "fs.preview.read",
    "fs.create",
    "fs.rename",
    "fs.duplicate",
    "fs.trash",
];

/// Limits for standard reads, text previews, and media previews.
const MAX_READ: u64 = 16 << 20;
const MAX_PREVIEW_TEXT: u64 = 2 << 20;
const MAX_PREVIEW_READ: u64 = 100 << 20;
const DEFAULT_READ: u64 = 1 << 20;

pub fn call(core: &Core, method: &str, p: &Value) -> RpcResult {
    match method {
        "git.changes" => {
            let wt = worktree(core, p)?;
            let limit = limit(p);
            let base = recorded_base(&wt);
            let project_default = crate::project_base::configured_base(&wt);
            let merged = merged_provider(core, &wt);
            let b = changes::branch_changes_with_default(
                &wt,
                limit,
                base.as_deref(),
                project_default.as_deref(),
                &merged,
            );
            let mut v = serde_json::to_value(&b).map_err(|e| RpcError::internal(e.to_string()))?;
            if p.get("line_counts")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let counts: serde_json::Map<String, Value> = changes::line_counts(&wt, &b)
                    .into_iter()
                    .filter(|(path, _)| b.files.iter().any(|f| &f.path == path))
                    .map(|(path, c)| (path, c.map_or(Value::Null, |(a, d)| json!([a, d]))))
                    .collect();
                v["line_counts"] = Value::Object(counts);
            }
            Ok(v)
        }
        "git.diff" => {
            let wt = worktree(core, p)?;
            let base = recorded_base(&wt);
            let project_default = crate::project_base::configured_base(&wt);
            let merged = merged_provider(core, &wt);
            let selected = p
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let s = changes::snapshot_with_default(
                &wt,
                limit(p),
                selected,
                base.as_deref(),
                project_default.as_deref(),
                &merged,
            );
            serde_json::to_value(&s).map_err(|e| RpcError::internal(e.to_string()))
        }
        "git.stats" => {
            let wt = worktree(core, p)?;
            Ok(serde_json::to_value(stats(core, &wt)).unwrap_or(Value::Null))
        }
        "fs.list" => {
            let root = inside(core, p, "root")?;
            let show_hidden = p
                .get("show_hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let entries = files::walk(Path::new(&root), show_hidden);
            let truncated = entries.len() >= files::MAX_ENTRIES;
            Ok(json!({"entries": entries, "truncated": truncated}))
        }
        "fs.dir" => {
            let dir = inside(core, p, "path")?;
            let show_hidden = p
                .get("show_hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match ops::dir(Path::new(&dir), show_hidden) {
                Some(entries) => Ok(json!({ "entries": entries })),
                None => Err(RpcError::invalid_params(format!("cannot list {dir}"))),
            }
        }
        // Writes: the Files tree's context menu. Never over something that
        // is there, never the worktree itself.
        "fs.create" => {
            let path = target(core, p, "path")?;
            let made = match p.get("kind").and_then(Value::as_str).unwrap_or("file") {
                "dir" => ops::create_dir(&path),
                "file" => {
                    ops::create_file(&path, p.get("text").and_then(Value::as_str).unwrap_or(""))
                }
                other => return Err(RpcError::invalid_params(format!("unknown kind {other}"))),
            };
            made.map(|()| json!({ "path": path })).map_err(refused)
        }
        "fs.rename" => {
            let from = target(core, p, "from")?;
            let to = target(core, p, "to")?;
            ops::rename(&from, &to)
                .map(|()| json!({ "path": to }))
                .map_err(refused)
        }
        "fs.duplicate" => {
            let path = target(core, p, "path")?;
            ops::duplicate(&path)
                .map(|dest| json!({ "path": dest }))
                .map_err(refused)
        }
        "fs.trash" => {
            let path = target(core, p, "path")?;
            ops::trash(&path)
                .map(|()| json!({ "ok": true }))
                .map_err(refused)
        }
        "fs.read" => {
            let path = readable(core, p, "path")?;
            let max = p
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_READ)
                .min(MAX_READ);
            // `base64`: a binary file's bytes too, for a page to show an image.
            let bytes = p.get("base64").and_then(Value::as_bool).unwrap_or(false);
            serde_json::to_value(files::read(Path::new(&path), max, bytes))
                .map_err(|e| RpcError::internal(e.to_string()))
        }
        "fs.preview.read" => {
            let path = preview_readable(p, "path")?;
            let bytes = p.get("base64").and_then(Value::as_bool).unwrap_or(false);
            let max = p
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_READ)
                .min(if bytes { MAX_PREVIEW_READ } else { MAX_PREVIEW_TEXT });
            let result = if bytes {
                let offset = p.get("offset").and_then(Value::as_u64).unwrap_or(0);
                let chunk = p
                    .get("chunk_bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(files::MAX_READ_CHUNK)
                    .min(files::MAX_READ_CHUNK);
                if chunk == 0 {
                    return Err(RpcError::invalid_params("chunk_bytes must be positive"));
                }
                files::read_bytes(Path::new(&path), max, offset, chunk)
            } else {
                files::read(Path::new(&path), max, false)
            };
            serde_json::to_value(result)
                .map_err(|e| RpcError::internal(e.to_string()))
        }
        _ => Err(RpcError::not_found(method)),
    }
}

fn limit(p: &Value) -> usize {
    p.get("limit")
        .and_then(Value::as_u64)
        .map_or(changes::MAX_LISTED, |n| n as usize)
}

/// `worktree_path`, when it is a worktree the core knows.
fn worktree(core: &Core, p: &Value) -> Result<String, RpcError> {
    let wt = p
        .get("worktree_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("worktree_path is required"))?;
    if core.live_worktrees().contains(wt) {
        Ok(wt.to_string())
    } else {
        Err(RpcError::invalid_params(format!(
            "not a worktree seahelm knows: {wt}"
        )))
    }
}

/// The path in `key`, when it lies inside a worktree the core knows.
fn inside(core: &Core, p: &Value, key: &str) -> Result<String, RpcError> {
    let path = p
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params(format!("{key} is required")))?;
    let live = core.live_worktrees();
    if files::within(Path::new(path), live.iter().map(String::as_str)) {
        Ok(path.to_string())
    } else {
        Err(RpcError::invalid_params(format!(
            "not inside a worktree seahelm knows: {path}"
        )))
    }
}

/// A path `fs.read` may access: inside a known worktree or system temp dir.
fn readable(core: &Core, p: &Value, key: &str) -> Result<String, RpcError> {
    let refused = match inside(core, p, key) {
        Ok(path) => return Ok(path),
        Err(e) => e,
    };
    let path = p.get(key).and_then(Value::as_str).unwrap_or_default();
    if in_temp(Path::new(path)) {
        Ok(path.to_string())
    } else {
        Err(refused)
    }
}

/// `fs.preview.read` accepts an absolute file path; access is user-client-only
/// at the socket boundary (`peer::guarded_call`).
fn preview_readable(p: &Value, key: &str) -> Result<String, RpcError> {
    let path = p
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params(format!("{key} is required")))?;
    if Path::new(path).is_absolute() {
        Ok(path.to_string())
    } else {
        Err(RpcError::invalid_params(format!(
            "{key} must be an absolute path"
        )))
    }
}

/// Whether `path` is in a temporary folder, as written and once its links
/// are followed: a link from there to anywhere else does not count.
fn in_temp(path: &Path) -> bool {
    let roots: Vec<PathBuf> = [std::env::temp_dir(), PathBuf::from("/tmp")]
        .into_iter()
        .flat_map(|r| [r.clone(), std::fs::canonicalize(&r).unwrap_or(r)])
        .collect();
    let roots: Vec<&str> = roots.iter().filter_map(|r| r.to_str()).collect();
    files::within(path, roots.iter().copied())
        && std::fs::canonicalize(path).is_ok_and(|real| files::within(&real, roots.iter().copied()))
}

/// A path to write: inside a worktree the core knows, but not one itself,
/// normalized (`..` resolved) so what is acted on is what was checked.
fn target(core: &Core, p: &Value, key: &str) -> Result<PathBuf, RpcError> {
    let path = inside(core, p, key)?;
    let norm = files::normalize(Path::new(&path))
        .ok_or_else(|| RpcError::invalid_params(format!("not an absolute path: {path}")))?;
    let is_worktree = core
        .live_worktrees()
        .iter()
        .filter_map(|w| files::normalize(Path::new(w)))
        .any(|w| w == norm);
    if is_worktree {
        return Err(RpcError::invalid_params(format!(
            "{path} is a worktree, not a file in one"
        )));
    }
    Ok(norm)
}

/// A write the filesystem refused (the name is taken, the file is gone):
/// its own code, so a client tells it from "the core cannot do this here"
/// and shows the message rather than doing the write itself.
pub const FS_REFUSED: i64 = -32060;

/// What the filesystem said, for the user to read.
fn refused(message: String) -> RpcError {
    RpcError {
        code: FS_REFUSED,
        message,
    }
}

/// The base the app recorded when it made the worktree
/// (`WorktreeBaseBranchStore`, `~/.config/seahelm/worktree-bases.json`).
fn recorded_base(wt: &str) -> Option<String> {
    let text =
        std::fs::read_to_string(crate::rpc::config_dir().join("worktree-bases.json")).ok()?;
    let map: HashMap<String, String> = serde_json::from_str(&text).ok()?;
    map.get(wt)
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty())
}

/// The worktree's PR as the core's poll last saw it, when merged: what
/// committed work is measured from. The branch must still contain its head
/// (`seahelm-core-git` checks), so a PR of another branch that bore the
/// same name changes nothing.
fn merged_provider(core: &Core, wt: &str) -> impl Fn(&str, &str) -> Vec<MergedHead> {
    let head = core
        .prs
        .status(wt)
        .filter(|pr| pr.state == crate::pr::State::Merged)
        .and_then(|pr| {
            pr.head_oid.map(|sha| MergedHead {
                number: pr.number,
                head_sha: sha,
            })
        });
    move |_: &str, _: &str| head.clone().into_iter().collect()
}

struct Committed {
    key: String,
    lines: (u64, u64),
    at: Instant,
}

/// The committed part changes only when HEAD, the base or a merged PR does;
/// re-measured now and then anyway.
const COMMITTED_TTL: Duration = Duration::from_secs(300);

fn committed_cache() -> &'static Mutex<HashMap<String, Committed>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Committed>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The fleet row's numbers: the cheap uncommitted part read every time, the
/// committed part kept per (HEAD, base, merged PR head).
fn stats(core: &Core, wt: &str) -> changes::Stats {
    let mut s = changes::uncommitted_stats(wt);
    let base = recorded_base(wt);
    let project_default = crate::project_base::configured_base(wt);
    let Some((base_ref, shas)) =
        changes::committed_key_with_default(wt, base.as_deref(), project_default.as_deref())
    else {
        return s;
    };
    let merged = merged_provider(core, wt);
    let merged_sha = merged("", "")
        .first()
        .map(|m| m.head_sha.clone())
        .unwrap_or_default();
    let key = format!("{base_ref} {shas} {merged_sha}");
    let now = Instant::now();
    let cached = {
        let cache = committed_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache
            .get(wt)
            .filter(|c| c.key == key && now.duration_since(c.at) < COMMITTED_TTL)
            .map(|c| c.lines)
    };
    let (a, d) = cached.unwrap_or_else(|| {
        let lines = changes::committed_outstanding_lines(wt, &base_ref, &merged);
        let mut cache = committed_cache().lock().unwrap_or_else(|e| e.into_inner());
        // Worktrees gone from the fleet drop out, so churn does not grow it.
        let live = core.live_worktrees();
        cache.retain(|w, _| live.contains(w));
        cache.insert(
            wt.to_string(),
            Committed {
                key,
                lines,
                at: now,
            },
        );
        lines
    });
    s.added += a;
    s.removed += d;
    s
}

#[cfg(test)]
mod tests {
    use crate::core::Core;
    use serde_json::{json, Value};
    use std::process::Command;

    fn git(dir: &str, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn call(core: &Core, method: &str, p: Value) -> Result<Value, String> {
        super::call(core, method, &p).map_err(|e| e.message)
    }

    /// The core answers for worktrees it knows, and for paths inside them,
    /// and nothing else.
    #[test]
    fn answers_only_for_worktrees_the_core_knows() {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::for_test(&tmp.path().join("cfg"));
        let repo = tmp.path().join("repo");
        let repo_s = repo.to_string_lossy().into_owned();
        git(
            &tmp.path().to_string_lossy(),
            &["init", "-q", "-b", "main", &repo_s],
        );
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo_s, &["add", "-A"]);
        git(&repo_s, &["commit", "-q", "-m", "init"]);
        git(&repo_s, &["checkout", "-q", "-b", "feat"]);
        std::fs::write(repo.join("b.txt"), "one\ntwo\n").unwrap();
        std::fs::write(tmp.path().join("secret.txt"), "no").unwrap();

        assert!(call(&core, "git.changes", json!({"worktree_path": repo_s}))
            .unwrap_err()
            .contains("not a worktree"));
        core.prs.set_listed(&[repo_s.clone()]);

        let c = call(
            &core,
            "git.changes",
            json!({"worktree_path": repo_s, "line_counts": true}),
        )
        .unwrap();
        assert_eq!(
            c["basis"],
            json!({"kind": "merge_result", "base_ref": "main"})
        );
        assert_eq!(
            c["files"],
            json!([{"path": "b.txt", "status": "A", "stage": "untracked"}])
        );
        assert_eq!(c["line_counts"]["b.txt"], json!([2, 0]));

        let d = call(
            &core,
            "git.diff",
            json!({"worktree_path": repo_s, "path": "b.txt"}),
        )
        .unwrap();
        assert!(
            d["parts"][1]["text"]
                .as_str()
                .unwrap()
                .contains("+one\n+two\n"),
            "{d}"
        );

        let s = call(&core, "git.stats", json!({"worktree_path": repo_s})).unwrap();
        assert_eq!(s["added"], 2);

        let l = call(&core, "fs.list", json!({"root": repo_s})).unwrap();
        assert_eq!(
            l["entries"],
            json!([{"path": "a.txt", "dir": false}, {"path": "b.txt", "dir": false}])
        );
        let r = call(&core, "fs.read", json!({"path": repo.join("a.txt")})).unwrap();
        assert_eq!(r, json!({"kind": "text", "text": "a\n", "size": 2}));

        // Directory browsing and general `fs.read` stay scoped. The
        // user-facing preview method accepts an absolute file elsewhere.
        let outside = tmp.path().to_string_lossy().into_owned();
        assert!(call(&core, "fs.dir", json!({"path": outside}))
            .unwrap_err()
            .contains("not inside"));
        // A file an agent left in a temporary folder reads (this test's
        // directory is in one); a symlink from temp to elsewhere does not.
        let shot = tmp.path().join("shot.txt");
        std::fs::write(&shot, "s").unwrap();
        assert_eq!(
            call(&core, "fs.read", json!({"path": shot})).unwrap()["text"],
            "s"
        );
        #[cfg(unix)]
        {
            let link = tmp.path().join("hosts-link");
            std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
            assert!(call(&core, "fs.read", json!({"path": link}))
                .unwrap_err()
                .contains("not inside"));
            assert!(call(&core, "fs.read", json!({"path": "/etc/hosts"})).is_err());
            assert!(call(&core, "fs.preview.read", json!({"path": "/etc/hosts"})).unwrap()["text"]
                .as_str()
                .is_some());
        }
        std::fs::remove_file(&shot).unwrap();
        let dir = call(&core, "fs.dir", json!({"path": repo_s})).unwrap();
        let mut names: Vec<_> = dir["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["a.txt", "b.txt"]);

        // A page previewing an image asks for the bytes.
        let png = repo.join("dot.png");
        std::fs::write(&png, [0x89u8, b'P', b'N', b'G', 0]).unwrap();
        let r = call(&core, "fs.read", json!({"path": png, "base64": true})).unwrap();
        assert_eq!(r, json!({"kind": "binary", "size": 5, "b64": "iVBORwA="}));
        let r = call(&core, "fs.read", json!({"path": png})).unwrap();
        assert_eq!(r, json!({"kind": "binary", "size": 5}));
        std::fs::remove_file(&png).unwrap();

        let new = repo.join("n.txt").to_string_lossy().into_owned();
        call(&core, "fs.create", json!({"path": new, "text": "hi"})).unwrap();
        assert!(call(&core, "fs.create", json!({"path": new}))
            .unwrap_err()
            .contains("already exists"));
        let moved = repo.join("m.txt").to_string_lossy().into_owned();
        call(&core, "fs.rename", json!({"from": new, "to": moved})).unwrap();
        let dup = call(&core, "fs.duplicate", json!({"path": moved})).unwrap();
        assert_eq!(dup["path"], json!(repo.join("m copy.txt")));
        assert!(
            call(&core, "fs.trash", json!({"path": repo_s}))
                .unwrap_err()
                .contains("is a worktree"),
            "the worktree itself is never thrown away"
        );
        assert!(call(
            &core,
            "fs.rename",
            json!({"from": moved, "to": tmp.path().join("out.txt")})
        )
        .unwrap_err()
        .contains("not inside"));

        let climbing = format!("{repo_s}/..");
        assert!(
            call(&core, "fs.dir", json!({"path": climbing})).is_err(),
            "no climbing out with .."
        );
    }
}
