//! Each worktree's Browser tabs across launches, in
//! `~/.config/seahelm/gpui-browser-tabs.json`: the macOS app's
//! `browser-tabs.json` shape (`kind`, `path`, `worktree` per record), kept in
//! a file of its own so the two clients, open together, never overwrite each
//! other's tabs. This client only has file and change tabs; a record of any
//! other kind (or one it cannot read) is skipped.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// A Browser item on disk. `path` is relative to `worktree`; a change also
/// says which side of the base it is on (`stage`), since the same file can
/// be changed both uncommitted and committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub kind: String,
    // Defaulted, so a record of a kind that has neither (a macOS PR tab)
    // still reads, and is then skipped rather than losing the whole file.
    #[serde(default)]
    pub worktree: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

impl Record {
    pub fn file(worktree: &str, path: &str) -> Self {
        Self { kind: "file".into(), worktree: worktree.into(), path: path.into(), stage: None }
    }

    pub fn change(worktree: &str, path: &str, committed: bool) -> Self {
        let stage = if committed { "committed" } else { "uncommitted" };
        Self { kind: "change".into(), worktree: worktree.into(), path: path.into(), stage: Some(stage.into()) }
    }

    /// A record this client can open.
    pub fn is_known(&self) -> bool {
        match self.kind.as_str() {
            "file" => !self.path.is_empty(),
            "change" => !self.path.is_empty() && matches!(self.stage.as_deref(), Some("committed" | "uncommitted")),
            _ => false,
        }
    }

    pub fn committed(&self) -> bool {
        self.stage.as_deref() == Some("committed")
    }

    /// What tells it apart among a worktree's tabs.
    pub fn key(&self) -> String {
        match self.kind.as_str() {
            "change" => format!("change:{}:{}", self.stage.as_deref().unwrap_or(""), self.path),
            kind => format!("{kind}:{}", self.path),
        }
    }
}

/// One worktree's Browser.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub tabs: Vec<Record>,
    /// Index into `tabs` of the one on show.
    #[serde(default)]
    pub active: Option<usize>,
    #[serde(default)]
    pub recent: Vec<Record>,
}

impl State {
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty() && self.recent.is_empty()
    }

    /// Without the records this client cannot open, `active` kept on the
    /// same tab (or the last one, when that one went).
    fn known(mut self) -> Self {
        let active_key = self.active.and_then(|i| self.tabs.get(i)).map(Record::key);
        self.tabs.retain(Record::is_known);
        self.recent.retain(Record::is_known);
        self.active = match active_key.and_then(|k| self.tabs.iter().position(|t| t.key() == k)) {
            Some(i) => Some(i),
            None if self.tabs.is_empty() => None,
            None => Some(self.tabs.len() - 1),
        };
        self
    }
}

fn path() -> std::path::PathBuf {
    crate::platform::config_dir().join("gpui-browser-tabs.json")
}

/// A worktree whose directory is gone while the one above it is still
/// there: deleted, not on a volume that is not mounted right now.
pub fn is_gone(worktree: &str, exists: &dyn Fn(&Path) -> bool) -> bool {
    let p = Path::new(worktree);
    let parent_there = p.parent().is_some_and(exists);
    !exists(p) && parent_there
}

/// Every worktree's Browser from `text`, less worktrees that are gone and
/// records this client cannot open.
pub fn parse(text: &str, exists: &dyn Fn(&Path) -> bool) -> HashMap<String, State> {
    let all: HashMap<String, State> = serde_json::from_str(text).unwrap_or_default();
    all.into_iter()
        .filter(|(wt, _)| !is_gone(wt, exists))
        .map(|(wt, s)| (wt, s.known()))
        .filter(|(_, s)| !s.is_empty())
        .collect()
}

pub fn load() -> HashMap<String, State> {
    match std::fs::read_to_string(path()) {
        Ok(text) => parse(&text, &|p| p.exists()),
        Err(_) => HashMap::new(),
    }
}

/// Written beside and moved over, off the UI thread, in the order saved
/// (`user_config::later`'s one worker).
pub fn save(states: &HashMap<String, State>) {
    let Ok(text) = serde_json::to_string_pretty(states) else { return };
    crate::user_config::later(move || {
        let p = path();
        let _ = std::fs::create_dir_all(crate::platform::config_dir());
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_is_gone_only_when_the_folder_above_it_is_there() {
        let exists = |p: &Path| p == Path::new("/repos");
        assert!(is_gone("/repos/wt", &exists), "deleted");
        assert!(!is_gone("/Volumes/off/wt", &exists), "an unmounted volume loses nothing");
        assert!(!is_gone("/repos", &exists), "still there");
    }

    #[test]
    fn reads_back_what_it_wrote_less_what_it_cannot_open() {
        let state = State {
            tabs: vec![
                Record::file("/w", "a.rs"),
                Record { kind: "web".into(), worktree: String::new(), path: String::new(), stage: None },
                Record::change("/w", "b.rs", true),
            ],
            active: Some(2),
            recent: vec![Record::file("/w", "a.rs")],
        };
        let text = serde_json::to_string(&HashMap::from([("/w".to_string(), state)])).unwrap();
        let back = parse(&text, &|_| true);
        let s = &back["/w"];
        assert_eq!(s.tabs, vec![Record::file("/w", "a.rs"), Record::change("/w", "b.rs", true)]);
        assert_eq!(s.active, Some(1), "still on the change tab");
        assert_eq!(s.recent.len(), 1);
    }

    #[test]
    fn reads_a_macos_record_of_its_kinds() {
        let text = r#"{"/w": {"tabs": [{"kind": "file", "worktree": "/w", "path": "a.rs"}, {"kind": "pr", "owner": "o", "repo": "r", "number": 1}], "active": 1, "recent": []}}"#;
        let back = parse(text, &|_| true);
        assert_eq!(back["/w"].tabs, vec![Record::file("/w", "a.rs")]);
        assert_eq!(back["/w"].active, Some(0), "the tab on show went: the last one left");
    }

    #[test]
    fn forgets_gone_worktrees_and_empty_ones() {
        let one = State { tabs: vec![Record::file("/repos/gone", "a")], active: Some(0), recent: vec![] };
        let text = serde_json::to_string(&HashMap::from([
            ("/repos/gone".to_string(), one.clone()),
            ("/repos/here".to_string(), State { tabs: vec![Record::file("/repos/here", "a")], ..one }),
            ("/repos/empty".to_string(), State::default()),
        ]))
        .unwrap();
        let back = parse(&text, &|p| p != Path::new("/repos/gone"));
        assert_eq!(back.keys().collect::<Vec<_>>(), vec!["/repos/here"]);
        assert!(parse("not json", &|_| true).is_empty());
    }

    #[test]
    fn keys_tell_the_two_sides_of_a_change_apart() {
        assert_ne!(Record::change("/w", "a", true).key(), Record::change("/w", "a", false).key());
        assert_ne!(Record::file("/w", "a").key(), Record::change("/w", "a", false).key());
    }
}
