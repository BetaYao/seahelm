//! Antigravity CLI (`agy`): `~/.gemini/config/hooks.json`, its global hooks
//! file. The file maps a hook's *name* to its events, so ours is one entry
//! of its own, `seahelm`, rewritten whole when it is not as required; every
//! other name is someone else's and is left alone. A file that is not a
//! JSON object is not ours to fix and is left alone too.
//!
//! `PreToolUse` is not wired: Antigravity reads that hook's stdout as a
//! permission decision it requires, and the bridge prints nothing there.
//! A turn's start comes from its first `PreInvocation`, its tools from
//! `PostToolUse`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{command_word, parse_object, pretty_sorted, reconcile_file, Platform};
use crate::Map;

/// The entry's name in hooks.json.
pub const ENTRY: &str = "seahelm";

/// The events seahelm listens to. `SessionStart` is also where the
/// `::seahelm-suggest::` guidance goes in (`suggest::session_start_output`).
/// Stop carries no reply text: the core reads the suggestion line from
/// `transcriptPath`.
pub const REQUIRED_EVENTS: [&str; 4] = ["SessionStart", "PreInvocation", "PostToolUse", "Stop"];

/// Seconds Antigravity waits on the bridge, which gives up on its own well
/// before that.
const TIMEOUT_SECS: u64 = 10;

/// `<hook> antigravity`.
pub fn hook_command(hook_cmd: &Path, platform: Platform) -> String {
    format!("{} antigravity", command_word(hook_cmd, platform))
}

/// The `seahelm` entry as it should read. Tool events take matcher groups,
/// the rest a flat list of handlers.
pub fn required_entry(hook_cmd: &Path, platform: Platform) -> Value {
    entry_running(&hook_command(hook_cmd, platform))
}

/// The `seahelm` entry with every event running `command`.
pub fn entry_running(command: &str) -> Value {
    let handler = json!({"type": "command", "command": command, "timeout": TIMEOUT_SECS});
    let mut entry = Map::new();
    for event in REQUIRED_EVENTS {
        let value = if event.ends_with("ToolUse") {
            json!([{"matcher": "*", "hooks": [handler.clone()]}])
        } else {
            json!([handler.clone()])
        };
        entry.insert(event.into(), value);
    }
    Value::Object(entry)
}

/// hooks.json's new contents, or None when it is already as required or is
/// not a JSON object.
pub fn reconcile_hooks_json(old: Option<&str>, hook_cmd: &Path, platform: Platform) -> Option<String> {
    reconcile_entry(old, required_entry(hook_cmd, platform))
}

/// [`reconcile_hooks_json`] for any `seahelm` entry.
pub fn reconcile_entry(old: Option<&str>, required: Value) -> Option<String> {
    let mut root = match old.filter(|t| !t.trim().is_empty()) {
        Some(text) => parse_object(Some(text))?,
        None => Map::new(),
    };
    if root.get(ENTRY) == Some(&required) {
        return None;
    }
    root.insert(ENTRY.into(), required);
    Some(pretty_sorted(&root))
}

pub fn hooks_path(home: &Path) -> PathBuf {
    home.join(".gemini").join("config").join("hooks.json")
}

pub fn install(home: &Path, hook_cmd: &Path, platform: Platform) -> io::Result<bool> {
    install_at(&hooks_path(home), hook_cmd, platform)
}

/// [`install`] against an explicit hooks.json.
pub fn install_at(path: &Path, hook_cmd: &Path, platform: Platform) -> io::Result<bool> {
    reconcile_file(path, |old| reconcile_hooks_json(old, hook_cmd, platform))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOOK: &str = "/Users/x/.local/bin/seahelm-hook";

    fn ensure(path: &Path) -> bool {
        install_at(path, Path::new(HOOK), Platform::Unix).unwrap()
    }

    fn read(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn writes_one_named_entry_and_settles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config").join("hooks.json");
        assert!(ensure(&path));
        let root = read(&path);
        let cmd = format!("{HOOK} antigravity");
        assert_eq!(root[ENTRY]["SessionStart"][0]["command"], cmd);
        assert_eq!(root[ENTRY]["Stop"][0]["type"], "command");
        assert_eq!(root[ENTRY]["PostToolUse"][0]["matcher"], "*");
        assert_eq!(root[ENTRY]["PostToolUse"][0]["hooks"][0]["command"], cmd);
        assert!(root[ENTRY].get("PreToolUse").is_none(), "its stdout would be a permission decision");
        assert!(!ensure(&path), "a second launch writes nothing");
    }

    #[test]
    fn keeps_other_hooks_and_fixes_ours() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.json");
        let mine = json!({"PreToolUse": [{"matcher": "run_command", "hooks": [{"command": "./audit.sh"}]}]});
        let stale = json!({"Stop": [{"command": "/old/seahelm-hook antigravity"}]});
        std::fs::write(&path, json!({"audit": mine, ENTRY: stale}).to_string()).unwrap();
        assert!(ensure(&path));
        let root = read(&path);
        assert_eq!(root["audit"], mine);
        assert_eq!(root[ENTRY], required_entry(Path::new(HOOK), Platform::Unix));
    }

    #[test]
    fn leaves_a_file_it_cannot_read_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.json");
        std::fs::write(&path, "[1, 2]").unwrap();
        assert!(!ensure(&path));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[1, 2]");
    }
}
