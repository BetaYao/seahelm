//! What a worktree still has to get into its base: uncommitted work, then
//! committed work the base does not have. Ported from `GitDiff.swift`
//! (`branchChangedFiles`, `snapshot`, `resolveBaseRef`, `freshestTrunk`,
//! `committedOutstandingLines`) and `WorktreeGitStats.swift`.
//!
//! A squash merge puts a branch's changes on the base without any of its
//! commits, so committed work is measured one of two ways:
//!  - after the head of a merged PR the branch still contains: that head is
//!    the one exact record of what went in;
//!  - otherwise, what merging HEAD into the base would change
//!    (`git merge-tree --write-tree`): work already in the base merges to
//!    nothing. If the base has since edited the same lines, the merge
//!    conflicts and the file is listed, flagged as conflicted.

use crate::parse::{self, ChangedFile, Stage, Status};
use crate::run;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Cap for the Changes list and the diff view. Beyond it the most recently
/// modified files are kept, so huge long-lived branches stay responsive.
pub const MAX_LISTED: usize = 100;
/// An untracked file over this is shown as added with no lines.
pub const MAX_SYNTHETIC_BYTES: u64 = 128 * 1024;

/// A PR merged into the base, named by its last commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MergedHead {
    pub number: u64,
    pub head_sha: String,
}

/// Merged PRs of `branch` into `base_branch`, newest merge first.
pub type MergedProvider<'a> = &'a dyn Fn(&str, &str) -> Vec<MergedHead>;

pub fn no_merged(_: &str, _: &str) -> Vec<MergedHead> {
    Vec::new()
}

/// What "still outstanding" was measured against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Basis {
    /// Only work after a merged PR's head commit.
    SinceMergedPr { pr: MergedHead, base_ref: String },
    /// What merging HEAD into the base would change.
    MergeResult { base_ref: String },
    /// No base ref: the working tree's own status only.
    WorkingTree,
}

impl Basis {
    pub fn base_ref(&self) -> Option<&str> {
        match self {
            Basis::SinceMergedPr { base_ref, .. } | Basis::MergeResult { base_ref } => {
                Some(base_ref)
            }
            Basis::WorkingTree => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BranchChanges {
    pub basis: Basis,
    /// Newest-first slice, capped at the limit asked for.
    pub files: Vec<ChangedFile>,
    /// Every change, before capping.
    pub total_count: usize,
    /// Committed files that would conflict when merged into the base.
    pub conflicted_paths: BTreeSet<String>,
    /// The commit the diff view compares the working tree against; None
    /// when there is only the index and working tree to go on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_anchor: Option<String>,
    /// Last fetch of the base's remote, Unix seconds. None for a local base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<f64>,
}

/// The branch a base ref names: `main` for `origin/main`.
pub fn branch_name(base_ref: &str) -> &str {
    base_ref.strip_prefix("origin/").unwrap_or(base_ref)
}

fn ref_exists(wt: &str, r: &str) -> bool {
    run::succeeds(wt, &["rev-parse", "--verify", "--quiet", r])
}

/// `origin/<name>` or the local `<name>`, whichever holds more of the base.
///
/// The remote-tracking ref is the default: `git fetch` moves it, while the
/// local branch moves only on a pull, so a root checkout that has not pulled
/// sits behind it. The local branch wins only when it is strictly ahead
/// (commits made on trunk, not pushed yet).
pub fn freshest_trunk(wt: &str, name: &str) -> Option<String> {
    let remote = format!("origin/{name}");
    match (ref_exists(wt, &remote), ref_exists(wt, name)) {
        (true, true) => {
            let counts: Vec<u64> = run::line(
                wt,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{remote}...{name}"),
                ],
            )
            .map(|l| {
                l.split('\t')
                    .filter_map(|c| c.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default();
            if counts.len() == 2 && counts[0] == 0 && counts[1] > 0 {
                Some(name.to_string())
            } else {
                Some(remote)
            }
        }
        (true, false) => Some(remote),
        (false, true) => Some(name.to_string()),
        (false, false) => None,
    }
}

/// The branch `origin/HEAD` points to (`"dev"` for `origin/dev`), if set.
pub fn origin_head_branch(wt: &str) -> Option<String> {
    let raw = run::line(wt, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])?;
    let name = raw.trim().strip_prefix("origin/").unwrap_or(raw.trim());
    (!name.is_empty() && name != "HEAD").then(|| name.to_string())
}

/// What seahelm recorded when it made the worktree beats guessing at a
/// trunk name (a worktree stacked on another branch has a base no trunk
/// name can name), except that a recorded local trunk is whichever of its
/// two refs is fresher. A recorded base that no longer resolves falls
/// through to the project default, `origin/HEAD`, then `main`/`master`.
pub fn resolve_base_ref(wt: &str, recorded: Option<&str>) -> Option<String> {
    resolve_base_ref_with_default(wt, recorded, None)
}

pub fn resolve_base_ref_with_default(
    wt: &str,
    recorded: Option<&str>,
    project_default: Option<&str>,
) -> Option<String> {
    let project_clean = project_default
        .map(|s| branch_name(s.trim()))
        .filter(|s| !s.is_empty());
    let origin_head = origin_head_branch(wt);

    let is_trunk = |name: &str| {
        name == "main"
            || name == "master"
            || project_clean == Some(name)
            || origin_head.as_deref() == Some(name)
    };

    if let Some(recorded) = recorded.map(str::trim).filter(|r| !r.is_empty()) {
        let bare = branch_name(recorded);
        if is_trunk(bare) {
            if let Some(t) = freshest_trunk(wt, bare) {
                return Some(t);
            }
        }
        if ref_exists(wt, recorded) {
            return Some(recorded.to_string());
        }
    }
    if let Some(name) = project_clean {
        if let Some(t) = freshest_trunk(wt, name) {
            return Some(t);
        }
    }
    if let Some(name) = origin_head.as_deref() {
        if let Some(t) = freshest_trunk(wt, name) {
            return Some(t);
        }
    }
    ["main", "master"]
        .iter()
        .find_map(|n| freshest_trunk(wt, n))
}

fn merge_base(wt: &str, base_ref: &str) -> Option<String> {
    run::line(wt, &["merge-base", "HEAD", base_ref])
}

fn name_status(wt: &str, args: &[&str], stage: Stage) -> Vec<ChangedFile> {
    let mut all = vec!["-c", "core.quotePath=false"];
    all.extend_from_slice(args);
    parse::name_status(&run::text(wt, &all).unwrap_or_default(), stage)
}

/// Tracked edits against HEAD, one entry per path however they are staged,
/// then untracked files. A repo with no commits has no HEAD to diff
/// against, so it gets plain status.
pub fn uncommitted(wt: &str) -> Vec<ChangedFile> {
    let status = parse::porcelain_status(
        &run::text(
            wt,
            &[
                "-c",
                "core.quotePath=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
            ],
        )
        .unwrap_or_default(),
    );
    if !ref_exists(wt, "HEAD") {
        return status;
    }
    let mut entries = name_status(
        wt,
        &["diff", "--name-status", "-z", "-M", "HEAD"],
        Stage::Unstaged,
    );
    let known: HashSet<String> = entries.iter().map(|e| e.path.clone()).collect();
    entries.extend(
        status
            .into_iter()
            .filter(|e| e.stage == Stage::Untracked && !known.contains(&e.path)),
    );
    entries
}

/// The newest merged PR whose head this branch still contains. A head the
/// branch does not contain — history rewritten, or never fetched — says
/// nothing about what is outstanding here.
fn merged_head(wt: &str, base_ref: &str, merged: MergedProvider) -> Option<MergedHead> {
    let branch = run::line(wt, &["branch", "--show-current"])?;
    let base_branch = branch_name(base_ref);
    if branch == base_branch {
        return None;
    }
    merged(&branch, base_branch)
        .into_iter()
        .find(|pr| run::succeeds(wt, &["merge-base", "--is-ancestor", &pr.head_sha, "HEAD"]))
}

fn merge_tree(wt: &str, base: &str) -> Option<(String, BTreeSet<String>)> {
    let out = run::capture(
        wt,
        &[
            "-c",
            "core.quotePath=false",
            "merge-tree",
            "--write-tree",
            "-z",
            "--name-only",
            "--no-messages",
            base,
            "HEAD",
        ],
    );
    parse::merge_tree(&String::from_utf8_lossy(&out.stdout), out.code?)
}

/// For git without `merge-tree --write-tree`: the branch's own commits,
/// less paths whose content already matches the base.
fn committed_by_content(wt: &str, merge_base: &str, base_ref: &str) -> Vec<ChangedFile> {
    let range = name_status(
        wt,
        &["diff", "--name-status", "-z", "-M", merge_base, "HEAD"],
        Stage::Committed,
    );
    let differing: HashSet<String> = name_status(
        wt,
        &["diff", "--name-status", "-z", "-M", base_ref, "HEAD"],
        Stage::Committed,
    )
    .into_iter()
    .flat_map(|e| std::iter::once(e.path).chain(e.old_path))
    .collect();
    range
        .into_iter()
        .filter(|e| {
            differing.contains(&e.path)
                || e.old_path.as_ref().is_some_and(|o| differing.contains(o))
        })
        .collect()
}

/// When `base_ref`'s remote was last fetched (FETCH_HEAD's mtime). None for
/// a local branch, which no fetch updates.
pub fn last_fetch(wt: &str, base_ref: &str) -> Option<f64> {
    let full = run::line(wt, &["rev-parse", "--symbolic-full-name", base_ref])?;
    if !full.starts_with("refs/remotes/") {
        return None;
    }
    let common = run::line(
        wt,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    mtime(&Path::new(&common).join("FETCH_HEAD"))
}

fn mtime(path: &Path) -> Option<f64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
}

/// Keep up to `limit` entries, newest mtime first; deleted or missing paths
/// sort last so live edits surface first.
pub fn cap_to_recent(entries: Vec<ChangedFile>, wt: &str, limit: usize) -> Vec<ChangedFile> {
    if entries.len() <= limit {
        return entries;
    }
    let root = Path::new(wt);
    let mut ranked: Vec<(ChangedFile, f64)> = entries
        .into_iter()
        .map(|e| {
            let t = mtime(&root.join(&e.path)).unwrap_or(f64::MIN);
            (e, t)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.path.cmp(&b.0.path))
    });
    ranked.into_iter().take(limit).map(|(e, _)| e).collect()
}

/// What this worktree still has to get into its base (see the module doc).
/// Falls back to working-tree status when no base ref exists.
pub fn branch_changes(
    wt: &str,
    limit: usize,
    recorded_base: Option<&str>,
    merged: MergedProvider,
) -> BranchChanges {
    branch_changes_with_default(wt, limit, recorded_base, None, merged)
}

pub fn branch_changes_with_default(
    wt: &str,
    limit: usize,
    recorded_base: Option<&str>,
    project_default: Option<&str>,
    merged: MergedProvider,
) -> BranchChanges {
    let uncommitted = uncommitted(wt);
    let mut basis = Basis::WorkingTree;
    let mut committed = Vec::new();
    let mut conflicted = BTreeSet::new();
    let mut anchor = None;
    let mut fetched_at = None;

    if let Some(base_ref) = resolve_base_ref_with_default(wt, recorded_base, project_default) {
        if let Some(mb) = merge_base(wt, &base_ref) {
            fetched_at = last_fetch(wt, &base_ref);
            if let Some(pr) = merged_head(wt, &base_ref, merged) {
                committed = name_status(
                    wt,
                    &["diff", "--name-status", "-z", "-M", &pr.head_sha, "HEAD"],
                    Stage::Committed,
                );
                anchor = Some(pr.head_sha.clone());
                basis = Basis::SinceMergedPr { pr, base_ref };
            } else {
                anchor = Some(mb.clone());
                if let Some((tree, conflicts)) = merge_tree(wt, &base_ref) {
                    committed = name_status(
                        wt,
                        &["diff", "--name-status", "-z", "-M", &base_ref, &tree],
                        Stage::Committed,
                    );
                    conflicted = conflicts;
                } else {
                    committed = committed_by_content(wt, &mb, &base_ref);
                }
                basis = Basis::MergeResult { base_ref };
            }
        }
    }

    // A file with uncommitted edits is listed once, as uncommitted: it has
    // to be committed before it can go anywhere.
    let uncommitted_paths: HashSet<String> = uncommitted
        .iter()
        .flat_map(|e| std::iter::once(e.path.clone()).chain(e.old_path.clone()))
        .collect();
    let mut all = uncommitted;
    all.extend(
        committed
            .into_iter()
            .filter(|e| !uncommitted_paths.contains(&e.path)),
    );
    let total_count = all.len();
    BranchChanges {
        basis,
        files: cap_to_recent(all, wt, limit),
        total_count,
        conflicted_paths: conflicted,
        diff_anchor: anchor,
        fetched_at,
    }
}

/// One stage's unified diff, git's own format (synthetic for untracked
/// files), for the client's diff parser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiffPart {
    pub stage: Stage,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    /// The files listed, `branch_changes`' slice (or only the one asked for).
    pub files: Vec<ChangedFile>,
    pub total_count: usize,
    pub parts: Vec<DiffPart>,
}

/// Diffs for the files `branch_changes` lists, each against its anchor (the
/// merge base, or a merged PR's head so already-merged work is not shown
/// again); with no base, staged and unstaged edits. Untracked files get a
/// synthetic all-added diff, empty for a binary or oversized file.
pub fn snapshot(
    wt: &str,
    limit: usize,
    selected: Option<&str>,
    recorded_base: Option<&str>,
    merged: MergedProvider,
) -> Snapshot {
    snapshot_with_default(wt, limit, selected, recorded_base, None, merged)
}

pub fn snapshot_with_default(
    wt: &str,
    limit: usize,
    selected: Option<&str>,
    recorded_base: Option<&str>,
    project_default: Option<&str>,
    merged: MergedProvider,
) -> Snapshot {
    let branch = branch_changes_with_default(wt, limit, recorded_base, project_default, merged);
    let files: Vec<ChangedFile> = match selected {
        Some(sel) => branch
            .files
            .iter()
            .filter(|f| f.path == sel || f.old_path.as_deref() == Some(sel))
            .cloned()
            .collect(),
        None => branch.files.clone(),
    };
    let total_count = if selected.is_none() {
        branch.total_count
    } else {
        files.len()
    };
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let mut parts = Vec::new();
    if !paths.is_empty() {
        let diff = |revs: &[&str]| {
            let mut args = vec!["-c", "core.quotePath=false", "diff", "--no-color", "-M"];
            args.extend_from_slice(revs);
            args.push("--");
            args.extend_from_slice(&paths);
            run::text(wt, &args).unwrap_or_default()
        };
        let mut known = HashSet::new();
        match &branch.diff_anchor {
            Some(anchor) => {
                let text = diff(&[anchor]);
                known.extend(diffed_paths(&text));
                parts.push(DiffPart {
                    stage: Stage::Unstaged,
                    text,
                });
            }
            None => {
                parts.push(DiffPart {
                    stage: Stage::Staged,
                    text: diff(&["--cached"]),
                });
                parts.push(DiffPart {
                    stage: Stage::Unstaged,
                    text: diff(&[]),
                });
            }
        }
        let synthetic: String = files
            .iter()
            .filter(|f| f.stage == Stage::Untracked && !known.contains(&f.path))
            .map(|f| synthetic_untracked_diff(wt, &f.path))
            .collect();
        if !synthetic.is_empty() {
            parts.push(DiffPart {
                stage: Stage::Untracked,
                text: synthetic,
            });
        }
    }
    Snapshot {
        files,
        total_count,
        parts,
    }
}

/// The `b/` paths a diff covers.
fn diffed_paths(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("+++ b/"))
        .map(str::to_string)
        .collect()
}

/// An untracked file as git would print it added: every line an addition.
/// A binary, unreadable or oversized file gets the header alone.
pub fn synthetic_untracked_diff(wt: &str, rel: &str) -> String {
    let path = Path::new(wt).join(rel);
    // A symlink is what git stores for it: its target, one line, no newline.
    if let Ok(target) = std::fs::read_link(&path) {
        return format!(
            "diff --git a/{rel} b/{rel}\nnew file mode 120000\n--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1 @@\n+{}\n",
            target.to_string_lossy()
        );
    }
    let mut out =
        format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    let text = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.is_file() && m.len() <= MAX_SYNTHETIC_BYTES)
        .and_then(|_| std::fs::read(&path).ok())
        .filter(|b| !b.contains(&0))
        .and_then(|b| String::from_utf8(b).ok());
    if let Some(text) = text {
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        out.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
        for l in lines {
            out.push('+');
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Lines of committed work `base_ref` lacks, measured as `branch_changes`
/// measures files. Uncommitted work is not in here.
pub fn committed_outstanding_lines(wt: &str, base_ref: &str, merged: MergedProvider) -> (u64, u64) {
    let Some(mb) = merge_base(wt, base_ref) else {
        return (0, 0);
    };
    let range: Vec<String> = if let Some(pr) = merged_head(wt, base_ref, merged) {
        vec![pr.head_sha, "HEAD".into()]
    } else if let Some((tree, _)) = merge_tree(wt, base_ref) {
        vec![base_ref.to_string(), tree]
    } else {
        vec![mb, "HEAD".into()]
    };
    let mut args = vec!["diff", "--numstat"];
    args.extend(range.iter().map(String::as_str));
    parse::numstat_total(&run::text(wt, &args).unwrap_or_default())
}

/// Caps on the untracked pass, so one stray multi-gigabyte file an agent
/// left behind cannot stall a poll. A file over the per-file ceiling is
/// skipped outright: at that size it is a log or an asset, not the work.
pub const MAX_UNTRACKED_FILES: usize = 500;
pub const MAX_UNTRACKED_BYTES: u64 = 8 << 20;
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 4 << 20;
/// How far git looks for a NUL before calling a blob binary.
const BINARY_SNIFF: usize = 8000;

/// Lines in one blob as `--numstat` counts them: newlines, plus one for a
/// trailing partial line; None for a binary blob.
pub fn line_count(data: &[u8]) -> Option<u64> {
    if data[..data.len().min(BINARY_SNIFF)].contains(&0) {
        return None;
    }
    let newlines = data.iter().filter(|&&b| b == b'\n').count() as u64;
    Some(newlines + u64::from(!data.is_empty() && data.last() != Some(&b'\n')))
}

/// Lines in each untracked, not ignored file, within the caps above.
pub fn untracked_lines(wt: &str) -> Vec<(String, Option<u64>)> {
    let out = run::capture_with(
        wt,
        &[
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        std::time::Duration::from_secs(30),
    );
    if !out.ok() {
        return Vec::new();
    }
    let root = Path::new(wt);
    let mut budget = MAX_UNTRACKED_BYTES as i64;
    let mut rows = Vec::new();
    for rel in String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .take(MAX_UNTRACKED_FILES)
    {
        if budget <= 0 {
            break;
        }
        let path = root.join(rel);
        // A symlink is one line to git (its target), whatever it points at.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            rows.push((rel.to_string(), Some(1)));
            continue;
        }
        let Some(size) = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
        else {
            continue;
        };
        if size == 0 {
            rows.push((rel.to_string(), Some(0)));
            continue;
        }
        if size > MAX_UNTRACKED_FILE_BYTES {
            continue;
        }
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        budget -= data.len() as i64;
        rows.push((rel.to_string(), line_count(&data)));
    }
    rows
}

/// Per-path lines added and removed for `branch_changes`' files (None for a
/// binary file or one not measured), for clients that show them per row.
pub fn line_counts(wt: &str, changes: &BranchChanges) -> HashMap<String, Option<(u64, u64)>> {
    let mut counts: HashMap<String, Option<(u64, u64)>> = HashMap::new();
    if run::succeeds(wt, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
        for (p, c) in parse::numstat(
            &run::text(
                wt,
                &[
                    "-c",
                    "core.quotePath=false",
                    "diff",
                    "--numstat",
                    "-M",
                    "HEAD",
                ],
            )
            .unwrap_or_default(),
        ) {
            counts.insert(p, c);
        }
    }
    if changes.files.iter().any(|f| f.stage == Stage::Untracked) {
        for (p, n) in untracked_lines(wt) {
            counts.insert(p, n.map(|n| (n, 0)));
        }
    }
    let committed_range: Option<Vec<String>> = match &changes.basis {
        Basis::SinceMergedPr { pr, .. } => Some(vec![pr.head_sha.clone(), "HEAD".into()]),
        Basis::MergeResult { base_ref } => merge_tree(wt, base_ref)
            .map(|(tree, _)| vec![base_ref.clone(), tree])
            .or_else(|| changes.diff_anchor.clone().map(|a| vec![a, "HEAD".into()])),
        Basis::WorkingTree => None,
    };
    if let Some(range) =
        committed_range.filter(|_| changes.files.iter().any(|f| f.stage == Stage::Committed))
    {
        let mut args = vec!["-c", "core.quotePath=false", "diff", "--numstat", "-M"];
        args.extend(range.iter().map(String::as_str));
        for (p, c) in parse::numstat(&run::text(wt, &args).unwrap_or_default()) {
            counts.entry(p).or_insert(c);
        }
    }
    counts
}

/// The fleet row's summary: lines still to go into a PR (uncommitted,
/// untracked, committed-not-in-base) and ahead/behind its upstream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub added: u64,
    pub removed: u64,
    /// Commits on HEAD not on upstream; None without an upstream.
    pub ahead: Option<u64>,
    /// Commits on upstream not on HEAD; None without an upstream.
    pub behind: Option<u64>,
}

/// The cheap part of `Stats`: uncommitted and untracked lines, and
/// ahead/behind. The committed part (`committed_outstanding_lines`) costs
/// more, so the caller caches it.
pub fn uncommitted_stats(wt: &str) -> Stats {
    let mut s = Stats::default();
    if let Some(out) = run::text(wt, &["diff", "--numstat", "HEAD"]) {
        let (a, d) = parse::numstat_total(&out);
        s.added += a;
        s.removed += d;
    }
    s.added += untracked_lines(wt)
        .into_iter()
        .filter_map(|(_, n)| n)
        .sum::<u64>();
    // "<behind>\t<ahead>"; fails without an upstream, leaving both None.
    if let Some(l) = run::line(
        wt,
        &["rev-list", "--count", "--left-right", "@{upstream}...HEAD"],
    ) {
        let cols: Vec<u64> = l
            .split('\t')
            .filter_map(|c| c.trim().parse().ok())
            .collect();
        if cols.len() == 2 {
            s.behind = Some(cols[0]);
            s.ahead = Some(cols[1]);
        }
    }
    s
}

/// HEAD's and the base's commits, the key a committed-lines answer holds
/// for. None without a base.
pub fn committed_key(wt: &str, recorded_base: Option<&str>) -> Option<(String, String)> {
    committed_key_with_default(wt, recorded_base, None)
}

pub fn committed_key_with_default(
    wt: &str,
    recorded_base: Option<&str>,
    project_default: Option<&str>,
) -> Option<(String, String)> {
    let base_ref = resolve_base_ref_with_default(wt, recorded_base, project_default)?;
    let shas = run::text(wt, &["rev-parse", "HEAD", &base_ref])?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!shas.is_empty()).then_some((base_ref, shas))
}

/// Everything at once, uncached: tests and one-off callers.
pub fn stats(wt: &str, recorded_base: Option<&str>, merged: MergedProvider) -> Stats {
    let mut s = uncommitted_stats(wt);
    if let Some(base_ref) = resolve_base_ref(wt, recorded_base) {
        let (a, d) = committed_outstanding_lines(wt, &base_ref, merged);
        s.added += a;
        s.removed += d;
    }
    s
}

/// Status letter for clients that take one (`M`, `A`, …, `?`).
pub fn status_char(s: Status) -> char {
    match s {
        Status::Added => 'A',
        Status::Modified => 'M',
        Status::Deleted => 'D',
        Status::Renamed => 'R',
        Status::Unknown => '?',
    }
}
