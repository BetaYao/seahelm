//! What a worktree still has to get into its base, read from git, and its
//! files: the logic behind seahelm-core's `git.changes`, `git.diff`,
//! `git.stats`, `fs.list` and `fs.read`, so every client (the macOS app, the
//! GPUI client, and later a client on another machine) asks the core rather
//! than reading the disk itself.
//!
//! Ported from the app's `Sources/Git/GitDiff.swift`,
//! `Sources/Git/WorktreeGitStats.swift`,
//! `Sources/UI/SidePanel/WorktreePathIndex.swift` and
//! `FileContentView.readContent`. Blocking: every call runs git or reads
//! the disk, so run it off any thread that must stay responsive.

pub mod changes;
pub mod files;
pub mod ops;
pub mod parse;
pub mod run;

pub use changes::{
    branch_changes, snapshot, stats, Basis, BranchChanges, MergedHead, Snapshot, Stats,
};
pub use parse::{ChangedFile, Stage, Status};

#[cfg(test)]
mod tests;
