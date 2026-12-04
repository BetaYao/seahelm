//! Real-git tests, ported from the app's `Tests/GitDiffTests.swift` and
//! `Tests/WorktreeGitStatsTests.swift` (same names, snake_case).

use crate::changes::{self, no_merged, Basis, MergedHead};
use crate::parse::{ChangedFile, Stage, Status};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(dir: &str, rel: &str, body: &str) {
    let p = Path::new(dir).join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn commit_all(dir: &str, msg: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
}

/// `repo` on main with `shared.txt` and `tracked.txt`, then on `feat`.
fn repo_with_feature_branch() -> (TempDir, String) {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo").to_string_lossy().into_owned();
    git(
        &t.path().to_string_lossy(),
        &["init", "-q", "-b", "main", &repo],
    );
    write(&repo, "shared.txt", "shared\n");
    write(&repo, "tracked.txt", "base\n");
    commit_all(&repo, "init");
    git(&repo, &["checkout", "-q", "-b", "feat"]);
    (t, repo)
}

/// main has `lines.txt`; `feat` changes its first line and adds `new.txt`;
/// main then gets the same change as one squash commit. Leaves main out.
fn squash_merged_repo() -> (TempDir, String) {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo").to_string_lossy().into_owned();
    git(
        &t.path().to_string_lossy(),
        &["init", "-q", "-b", "main", &repo],
    );
    write(&repo, "lines.txt", "one\ntwo\nthree\n");
    commit_all(&repo, "init");
    git(&repo, &["checkout", "-q", "-b", "feat"]);
    write(&repo, "lines.txt", "ONE\ntwo\nthree\n");
    write(&repo, "new.txt", "new\n");
    commit_all(&repo, "feat: the PR");
    git(&repo, &["checkout", "-q", "main"]);
    write(&repo, "lines.txt", "ONE\ntwo\nthree\n");
    write(&repo, "new.txt", "new\n");
    commit_all(&repo, "the PR, squashed");
    (t, repo)
}

/// The stats tests' repo: main with `tracked.txt` = a, b, c.
fn stats_repo() -> (TempDir, String) {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo").to_string_lossy().into_owned();
    git(
        &t.path().to_string_lossy(),
        &["init", "-q", "-b", "main", &repo],
    );
    write(&repo, "tracked.txt", "a\nb\nc\n");
    commit_all(&repo, "init");
    (t, repo)
}

fn add_worktree(t: &TempDir, repo: &str, branch: &str, from: &str) -> String {
    let path = t
        .path()
        .join(format!("wt-{}", branch.replace('/', "-")))
        .to_string_lossy()
        .into_owned();
    git(repo, &["worktree", "add", "-q", &path, "-b", branch, from]);
    path
}

fn paths(files: &[ChangedFile]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

// GitDiffTests

#[test]
fn branch_changes_include_committed_files_after_commit() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "tracked.txt", "feature-body\n");
    write(&repo, "untracked.txt", "brand-new\n");
    git(&repo, &["add", "tracked.txt"]);
    git(&repo, &["commit", "-q", "-m", "feature commit"]);
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    assert_eq!(b.basis.base_ref(), Some("main"));
    let p = paths(&b.files);
    assert!(
        p.contains(&"tracked.txt"),
        "committed-on-branch file stays visible"
    );
    assert!(p.contains(&"untracked.txt"));
    assert!(!p.contains(&"shared.txt"));
}

#[test]
fn snapshot_keeps_committed_diff_after_clean_working_tree() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "tracked.txt", "feature-body\n");
    commit_all(&repo, "feature commit");
    let s = changes::snapshot(&repo, 100, None, None, &no_merged);
    assert!(s.files.iter().any(|f| f.path == "tracked.txt"));
    let text: String = s.parts.iter().map(|p| p.text.as_str()).collect();
    assert!(text.contains("+++ b/tracked.txt") && text.contains("+feature-body"));
}

#[test]
fn snapshot_can_load_only_selected_file() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "tracked.txt", "tracked-feature\n");
    write(&repo, "shared.txt", "shared-feature\n");
    let s = changes::snapshot(&repo, 100, Some("tracked.txt"), None, &no_merged);
    assert_eq!(paths(&s.files), vec!["tracked.txt"]);
    assert_eq!(s.total_count, 1);
    let text: String = s.parts.iter().map(|p| p.text.as_str()).collect();
    assert!(text.contains("b/tracked.txt") && !text.contains("shared.txt"));
}

#[test]
fn snapshot_shows_untracked_files_as_added() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "fresh.txt", "one\ntwo\n");
    let s = changes::snapshot(&repo, 100, None, None, &no_merged);
    let part = s
        .parts
        .iter()
        .find(|p| p.stage == Stage::Untracked)
        .expect("a synthetic part");
    assert!(
        part.text.contains("new file mode") && part.text.contains("@@ -0,0 +1,2 @@\n+one\n+two\n"),
        "{}",
        part.text
    );
}

#[test]
fn on_main_clean_working_tree_shows_no_branch_changes() {
    let (_t, repo) = stats_repo();
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    assert_eq!(b.basis.base_ref(), Some("main"));
    assert!(b.files.is_empty());
    assert_eq!(b.total_count, 0);
}

#[test]
fn branch_changes_respects_limit_and_reports_total() {
    let (_t, repo) = repo_with_feature_branch();
    for i in 0..5 {
        write(&repo, &format!("f{i}.txt"), &format!("body-{i}\n"));
        // Stagger mtimes so capping is deterministic.
        let f = std::fs::File::options()
            .write(true)
            .open(Path::new(&repo).join(format!("f{i}.txt")))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(i))
            .unwrap();
    }
    let b = changes::branch_changes(&repo, 2, None, &no_merged);
    assert_eq!(b.total_count, 5);
    let mut p = paths(&b.files);
    p.sort();
    assert_eq!(p, vec!["f3.txt", "f4.txt"]);
}

#[test]
fn squash_merged_branch_is_clean_after_the_base_edits_those_files_again() {
    let (_t, repo) = squash_merged_repo();
    write(&repo, "lines.txt", "ONE\ntwo\nTHREE on main\n");
    commit_all(&repo, "main: edit another line");
    git(&repo, &["checkout", "-q", "feat"]);
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    assert_eq!(
        b.basis,
        Basis::MergeResult {
            base_ref: "main".into()
        }
    );
    assert!(b.files.is_empty());
    assert!(b.conflicted_paths.is_empty());
}

#[test]
fn same_lines_edited_after_a_squash_are_flagged_as_conflicts() {
    let (_t, repo) = squash_merged_repo();
    write(&repo, "lines.txt", "ONE again on main\ntwo\nthree\n");
    commit_all(&repo, "main: rewrite the squashed line");
    git(&repo, &["checkout", "-q", "feat"]);
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    assert_eq!(paths(&b.files), vec!["lines.txt"]);
    assert_eq!(b.files[0].stage, Stage::Committed);
    assert_eq!(
        b.conflicted_paths.iter().collect::<Vec<_>>(),
        vec!["lines.txt"]
    );
}

#[test]
fn merged_pr_counts_only_the_work_after_its_head() {
    let (_t, repo) = squash_merged_repo();
    write(&repo, "lines.txt", "ONE again on main\ntwo\nthree\n");
    commit_all(&repo, "main: rewrite the squashed line");
    git(&repo, &["checkout", "-q", "feat"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    write(&repo, "after.txt", "later\n");
    commit_all(&repo, "feat: after the PR merged");
    let asked = std::cell::RefCell::new(None);
    let pr = MergedHead {
        number: 42,
        head_sha: head.clone(),
    };
    let provider = |branch: &str, base: &str| {
        *asked.borrow_mut() = Some((branch.to_string(), base.to_string()));
        vec![pr.clone()]
    };
    let b = changes::branch_changes(&repo, 100, None, &provider);
    assert_eq!(
        *asked.borrow(),
        Some(("feat".to_string(), "main".to_string()))
    );
    assert_eq!(
        b.basis,
        Basis::SinceMergedPr {
            pr,
            base_ref: "main".into()
        }
    );
    assert_eq!(paths(&b.files), vec!["after.txt"]);
    assert_eq!(b.files[0].stage, Stage::Committed);
    assert_eq!(b.diff_anchor.as_deref(), Some(head.as_str()));
    assert!(b.conflicted_paths.is_empty());
}

#[test]
fn merged_pr_whose_head_the_branch_lacks_is_ignored() {
    let (_t, repo) = squash_merged_repo();
    let main_tip = git(&repo, &["rev-parse", "main"]);
    git(&repo, &["checkout", "-q", "feat"]);
    let provider = |_: &str, _: &str| {
        vec![MergedHead {
            number: 7,
            head_sha: main_tip.clone(),
        }]
    };
    let b = changes::branch_changes(&repo, 100, None, &provider);
    assert_eq!(
        b.basis,
        Basis::MergeResult {
            base_ref: "main".into()
        }
    );
}

#[test]
fn uncommitted_edit_to_a_committed_file_is_listed_once_as_uncommitted() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "tracked.txt", "feature\n");
    write(&repo, "other.txt", "other\n");
    commit_all(&repo, "feat: two files");
    write(&repo, "tracked.txt", "feature, edited again\n");
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    let unc: Vec<&str> = b
        .files
        .iter()
        .filter(|f| f.stage != Stage::Committed)
        .map(|f| f.path.as_str())
        .collect();
    let com: Vec<&str> = b
        .files
        .iter()
        .filter(|f| f.stage == Stage::Committed)
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(unc, vec!["tracked.txt"]);
    assert_eq!(com, vec!["other.txt"]);
    assert_eq!(b.total_count, 2);
}

#[test]
fn non_ascii_paths_come_through_unquoted() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "文档/说明.md", "你好\n");
    commit_all(&repo, "feat: 中文");
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    assert_eq!(paths(&b.files), vec!["文档/说明.md"]);
    assert_eq!(b.files[0].status, Status::Added);
}

#[test]
fn line_counts_cover_every_stage() {
    let (_t, repo) = repo_with_feature_branch();
    write(&repo, "committed.txt", "1\n2\n");
    commit_all(&repo, "work");
    write(&repo, "tracked.txt", "base\nmore\n");
    write(&repo, "draft.txt", "a\nb\nc\n");
    let b = changes::branch_changes(&repo, 100, None, &no_merged);
    let c = changes::line_counts(&repo, &b);
    assert_eq!(c.get("committed.txt"), Some(&Some((2, 0))));
    assert_eq!(c.get("tracked.txt"), Some(&Some((1, 0))));
    assert_eq!(c.get("draft.txt"), Some(&Some((3, 0))));
}

// WorktreeGitStatsTests

#[test]
fn untracked_file_counts_toward_added() {
    let (_t, repo) = stats_repo();
    write(&repo, "tracked.txt", "a\nb\nc\nd\n");
    write(&repo, "staged-new.txt", "p\nq\n");
    git(&repo, &["add", "staged-new.txt"]);
    write(&repo, "brand-new.txt", "x\ny\nz\n");
    // 1 tracked edit + 2 staged + 3 untracked.
    assert_eq!(changes::stats(&repo, None, &no_merged).added, 6);
}

fn untracked_total(repo: &str) -> u64 {
    changes::untracked_lines(repo)
        .into_iter()
        .filter_map(|(_, n)| n)
        .sum()
}

#[test]
fn last_line_without_newline_still_counts() {
    let (_t, repo) = stats_repo();
    write(&repo, "partial.txt", "one\ntwo");
    assert_eq!(untracked_total(&repo), 2);
}

#[test]
fn untracked_binary_file_contributes_nothing() {
    let (_t, repo) = stats_repo();
    let mut bytes = vec![0u8, 1, 2];
    bytes.extend(std::iter::repeat(b'\n').take(40));
    std::fs::write(Path::new(&repo).join("blob.bin"), bytes).unwrap();
    assert_eq!(untracked_total(&repo), 0);
}

#[test]
fn ignored_files_are_not_counted() {
    let (_t, repo) = stats_repo();
    write(&repo, ".gitignore", "build/\n");
    commit_all(&repo, "ignore build");
    write(&repo, "build/out.txt", "junk\njunk\njunk\n");
    assert_eq!(untracked_total(&repo), 0);
}

/// git stores a symlink as its target, one line: what it points at is not
/// counted (twice, for two links to one big file).
#[cfg(unix)]
#[test]
fn an_untracked_symlink_counts_as_one_line() {
    let (_t, repo) = stats_repo();
    write(&repo, "big.py", &"x\n".repeat(100));
    std::os::unix::fs::symlink("big.py", Path::new(&repo).join("a")).unwrap();
    std::os::unix::fs::symlink("big.py", Path::new(&repo).join("b")).unwrap();
    assert_eq!(untracked_total(&repo), 102);
    let diff = changes::synthetic_untracked_diff(&repo, "a");
    assert!(
        diff.contains("new file mode 120000") && diff.ends_with("@@ -0,0 +1 @@\n+big.py\n"),
        "{diff}"
    );
}

#[test]
fn empty_untracked_file_counts_no_lines() {
    let (_t, repo) = stats_repo();
    write(&repo, "empty.txt", "");
    assert_eq!(untracked_total(&repo), 0);
}

#[test]
fn clean_worktree_reports_nothing() {
    let (_t, repo) = stats_repo();
    let s = changes::stats(&repo, None, &no_merged);
    assert_eq!(
        (s.added, s.removed, s.ahead, s.behind),
        (0, 0, None, None),
        "no upstream: ahead/behind unknown, not zero"
    );
}

#[test]
fn committed_branch_work_counts() {
    let (t, repo) = stats_repo();
    let wt = add_worktree(&t, &repo, "feat/x", "main");
    write(&wt, "new.txt", "1\n2\n3\n4\n");
    write(&wt, "tracked.txt", "a\nc\n");
    commit_all(&wt, "work");
    let s = changes::stats(&wt, Some("main"), &no_merged);
    assert_eq!((s.added, s.removed), (4, 1));
}

#[test]
fn committed_and_uncommitted_add_up() {
    let (t, repo) = stats_repo();
    let wt = add_worktree(&t, &repo, "feat/x", "main");
    write(&wt, "committed.txt", "1\n2\n");
    commit_all(&wt, "work");
    write(&wt, "draft.txt", "3\n4\n5\n");
    assert_eq!(changes::stats(&wt, Some("main"), &no_merged).added, 5);
}

#[test]
fn squash_merged_work_counts_nothing() {
    let (t, repo) = stats_repo();
    let wt = add_worktree(&t, &repo, "feat/x", "main");
    write(&wt, "new.txt", "1\n2\n");
    commit_all(&wt, "work");
    write(&repo, "new.txt", "1\n2\n");
    commit_all(&repo, "squash feat/x");
    let s = changes::stats(&wt, Some("main"), &no_merged);
    assert_eq!((s.added, s.removed), (0, 0));
}

#[test]
fn work_after_a_merged_pr_head_only_counts() {
    let (t, repo) = stats_repo();
    let wt = add_worktree(&t, &repo, "feat/x", "main");
    write(&wt, "merged.txt", "1\n2\n");
    commit_all(&wt, "merged work");
    let head = git(&wt, &["rev-parse", "HEAD"]);
    write(&wt, "later.txt", "3\n");
    commit_all(&wt, "later work");
    let provider = |_: &str, _: &str| {
        vec![MergedHead {
            number: 1,
            head_sha: head.clone(),
        }]
    };
    assert_eq!(changes::stats(&wt, Some("main"), &provider).added, 1);
}

#[test]
fn stale_local_main_is_not_the_base() {
    let (t, repo) = stats_repo();
    let old_main = git(&repo, &["rev-parse", "main"]);
    write(&repo, "others.txt", "x\ny\nz\n");
    commit_all(&repo, "someone else's merged PR");
    git(&repo, &["update-ref", "refs/remotes/origin/main", "main"]);
    let wt = add_worktree(&t, &repo, "feat/x", "origin/main");
    write(&wt, "mine.txt", "1\n");
    commit_all(&wt, "my work");
    git(&repo, &["update-ref", "refs/heads/main", &old_main]);
    assert_eq!(
        changes::freshest_trunk(&wt, "main").as_deref(),
        Some("origin/main")
    );
    assert_eq!(changes::stats(&wt, Some("main"), &no_merged).added, 1);
}

#[test]
fn local_main_ahead_of_origin_is_the_base() {
    let (_t, repo) = stats_repo();
    git(&repo, &["update-ref", "refs/remotes/origin/main", "main"]);
    write(&repo, "unpushed.txt", "x\n");
    commit_all(&repo, "unpushed");
    assert_eq!(
        changes::freshest_trunk(&repo, "main").as_deref(),
        Some("main")
    );
}

#[test]
fn diverged_trunk_prefers_origin() {
    let (_t, repo) = stats_repo();
    git(&repo, &["checkout", "-q", "-b", "other"]);
    write(&repo, "o.txt", "o\n");
    commit_all(&repo, "origin side");
    git(&repo, &["update-ref", "refs/remotes/origin/main", "other"]);
    git(&repo, &["checkout", "-q", "main"]);
    write(&repo, "l.txt", "l\n");
    commit_all(&repo, "local side");
    assert_eq!(
        changes::freshest_trunk(&repo, "main").as_deref(),
        Some("origin/main")
    );
}
