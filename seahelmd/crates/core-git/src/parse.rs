//! git's machine-readable outputs, parsed. Ported from `GitDiff.swift`
//! (`parseNameStatus`, `parsePorcelainStatus`, `parseMergeTree`,
//! `parseNumstat`).

use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Staged,
    Unstaged,
    Untracked,
    /// Committed on the branch, but not yet in its base.
    Committed,
}

/// `A`, `M`, `D`, `R`, or `?` — `DiffFile.FileStatus`'s raw values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Status {
    #[serde(rename = "A")]
    Added,
    #[serde(rename = "M")]
    Modified,
    #[serde(rename = "D")]
    Deleted,
    #[serde(rename = "R")]
    Renamed,
    #[serde(rename = "?")]
    Unknown,
}

impl Status {
    /// A copy is an addition, as the app shows it.
    pub fn from_char(c: char) -> Status {
        match c {
            'A' | 'C' => Status::Added,
            'M' => Status::Modified,
            'D' => Status::Deleted,
            'R' => Status::Renamed,
            _ => Status::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: Status,
    pub stage: Stage,
}

impl ChangedFile {
    pub fn new(
        path: impl Into<String>,
        old_path: Option<String>,
        status: Status,
        stage: Stage,
    ) -> Self {
        ChangedFile {
            path: path.into(),
            old_path,
            status,
            stage,
        }
    }
}

fn fields(output: &str) -> Vec<&str> {
    output.split('\0').filter(|f| !f.is_empty()).collect()
}

/// `git diff --name-status -z`: `M\0path\0`, or `R100\0old\0new\0` for a
/// rename or copy.
pub fn name_status(output: &str, stage: Stage) -> Vec<ChangedFile> {
    let records = fields(output);
    let mut entries = Vec::new();
    let mut i = 0;
    while i < records.len() {
        let Some(c) = records[i].chars().next() else {
            i += 1;
            continue;
        };
        if c == 'R' || c == 'C' {
            if i + 2 >= records.len() {
                break;
            }
            entries.push(ChangedFile::new(
                records[i + 2],
                Some(records[i + 1].to_string()),
                Status::Renamed,
                stage,
            ));
            i += 3;
        } else {
            if i + 1 >= records.len() {
                break;
            }
            entries.push(ChangedFile::new(
                records[i + 1],
                None,
                Status::from_char(c),
                stage,
            ));
            i += 2;
        }
    }
    entries
}

/// `git status --porcelain=v1 -z`: one entry per side that changed (index,
/// then working tree), untracked files as additions.
pub fn porcelain_status(output: &str) -> Vec<ChangedFile> {
    let records = fields(output);
    let mut entries = Vec::new();
    let mut i = 0;
    while i < records.len() {
        let record = records[i];
        let mut chars = record.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else {
            i += 1;
            continue;
        };
        if record.len() < 3 {
            i += 1;
            continue;
        }
        let path = &record[3..];
        let renamed = matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C');
        let old_path = (renamed && i + 1 < records.len()).then(|| records[i + 1].to_string());
        if x == '?' && y == '?' {
            entries.push(ChangedFile::new(
                path,
                None,
                Status::Added,
                Stage::Untracked,
            ));
        } else {
            for (side, stage) in [(x, Stage::Staged), (y, Stage::Unstaged)] {
                if side != ' ' {
                    let status = Status::from_char(side);
                    let old = if status == Status::Renamed {
                        old_path.clone()
                    } else {
                        None
                    };
                    entries.push(ChangedFile::new(path, old, status, stage));
                }
            }
        }
        i += if renamed { 2 } else { 1 };
    }
    entries
}

/// `git merge-tree --write-tree -z --name-only`: exit 0 is a clean merge
/// and 1 a conflicted one; anything else is an error. The output is the
/// tree id, then each conflicted path, all NUL-terminated.
pub fn merge_tree(output: &str, code: i32) -> Option<(String, BTreeSet<String>)> {
    if code != 0 && code != 1 {
        return None;
    }
    let mut parts = output.split('\0');
    let tree = parts.next()?.trim().to_string();
    if tree.is_empty() {
        return None;
    }
    let conflicted = if code == 1 {
        parts
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        BTreeSet::new()
    };
    Some((tree, conflicted))
}

/// `git diff --numstat` summed. A binary file prints `-` for both counts and
/// adds nothing.
pub fn numstat_total(output: &str) -> (u64, u64) {
    numstat(output).into_iter().fold((0, 0), |(a, d), (_, c)| {
        (a + c.map_or(0, |c| c.0), d + c.map_or(0, |c| c.1))
    })
}

/// `git diff --numstat` per path (the new path of a rename); None for a
/// binary file.
pub fn numstat(output: &str) -> Vec<(String, Option<(u64, u64)>)> {
    output
        .lines()
        .filter_map(|line| {
            let mut cols = line.splitn(3, '\t');
            let added = cols.next()?;
            let removed = cols.next()?;
            let path = renamed_to(cols.next()?);
            let counts = added.parse::<u64>().ok().zip(removed.parse::<u64>().ok());
            Some((path, counts))
        })
        .collect()
}

/// numstat names a rename `old => new` or `dir/{old => new}/f`.
fn renamed_to(path: &str) -> String {
    if let (Some(open), Some(close)) = (path.find('{'), path.find('}')) {
        if let Some(arrow) = path[open..close].find(" => ") {
            let new = &path[open + arrow + 4..close];
            let joined = format!("{}{}{}", &path[..open], new, &path[close + 1..]);
            return joined.replace("//", "/");
        }
    }
    match path.find(" => ") {
        Some(arrow) => path[arrow + 4..].to_string(),
        None => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_name_status_modified_and_added() {
        let entries = name_status("M\0f.txt\0A\0g.txt\0", Stage::Unstaged);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            ChangedFile::new("f.txt", None, Status::Modified, Stage::Unstaged)
        );
        assert_eq!(entries[1].path, "g.txt");
        assert_eq!(entries[1].status, Status::Added);
    }

    #[test]
    fn parse_name_status_rename() {
        let entries = name_status("R100\0old.txt\0new.txt\0", Stage::Unstaged);
        assert_eq!(
            entries,
            vec![ChangedFile::new(
                "new.txt",
                Some("old.txt".into()),
                Status::Renamed,
                Stage::Unstaged
            )]
        );
    }

    #[test]
    fn parse_name_status_deleted() {
        let entries = name_status("D\0gone.txt\0", Stage::Committed);
        assert_eq!(
            entries,
            vec![ChangedFile::new(
                "gone.txt",
                None,
                Status::Deleted,
                Stage::Committed
            )]
        );
    }

    #[test]
    fn porcelain_lists_each_side_and_untracked() {
        let entries = porcelain_status("MM both.txt\0?? new.txt\0R  to.txt\0from.txt\0");
        assert_eq!(
            entries,
            vec![
                ChangedFile::new("both.txt", None, Status::Modified, Stage::Staged),
                ChangedFile::new("both.txt", None, Status::Modified, Stage::Unstaged),
                ChangedFile::new("new.txt", None, Status::Added, Stage::Untracked),
                ChangedFile::new(
                    "to.txt",
                    Some("from.txt".into()),
                    Status::Renamed,
                    Stage::Staged
                ),
            ]
        );
    }

    #[test]
    fn parse_merge_tree_reads_tree_and_conflicts() {
        let (tree, conflicted) = merge_tree("0123abcd\0", 0).unwrap();
        assert_eq!(tree, "0123abcd");
        assert!(conflicted.is_empty());
        let (tree, conflicted) = merge_tree("0123abcd\0a.txt\0dir/b.txt\0", 1).unwrap();
        assert_eq!(tree, "0123abcd");
        assert_eq!(
            conflicted.into_iter().collect::<Vec<_>>(),
            vec!["a.txt", "dir/b.txt"]
        );
        // 128/129: an error, such as a git too old for --write-tree.
        assert!(merge_tree("usage: git merge-tree", 129).is_none());
        assert!(merge_tree("", 0).is_none());
    }

    #[test]
    fn numstat_skips_binary_and_follows_renames() {
        let out =
            "3\t1\ta.txt\n-\t-\timg.png\n2\t0\tsrc/{old => new}/f.rs\n1\t1\told.txt => new.txt\n";
        assert_eq!(numstat_total(out), (6, 2));
        let rows = numstat(out);
        assert_eq!(rows[1], ("img.png".to_string(), None));
        assert_eq!(rows[2].0, "src/new/f.rs");
        assert_eq!(rows[3].0, "new.txt");
    }
}
