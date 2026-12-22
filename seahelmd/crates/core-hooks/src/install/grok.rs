//! Grok: the hooks seahelm needs in `~/.grok/hooks/seahelm.json`, merged
//! beside whatever else is there. Native matcher groups, not Cursor's
//! `hooks.json` entries (`cursor_hook_entries` is off by default).

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::merge::{self, as_groups};
use super::{command_word, parse_object, pretty_sorted, reconcile_file, Platform};
use crate::Map;

/// The events seahelm reports. Grok has no `CwdChanged`.
pub const REQUIRED_EVENTS: [&str; 10] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "Notification",
];

/// `<hook> grok`: the argument declares the source.
pub fn hook_command(hook_cmd: &Path, platform: Platform) -> String {
    format!("{} grok", command_word(hook_cmd, platform))
}

pub fn hook_entry(hook_cmd: &Path, platform: Platform) -> Value {
    serde_json::json!({"type": "command", "command": hook_command(hook_cmd, platform)})
}

pub fn is_seahelm_managed(entry: Option<&Value>) -> bool {
    entry.is_some_and(|e| {
        let s = e.to_string();
        s.contains("/webhook") || s.contains("seahelm-hook")
    })
}

pub fn entries_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    a.map(merge::canonical) == b.map(merge::canonical)
}

pub fn reconcile(existing: &Map, hook_cmd: &Path, platform: Platform) -> (Map, bool) {
    let mut hooks = existing.clone();
    let mut changed = false;
    let entry = hook_entry(hook_cmd, platform);

    for event in REQUIRED_EVENTS {
        let groups = match hooks.get(event) {
            None => Vec::new(),
            Some(v) => match as_groups(v) {
                Some(g) => g,
                None => continue,
            },
        };
        if let Some(merged) = merge::merging(&groups, &entry) {
            hooks.insert(event.into(), Value::Array(merged));
            changed = true;
        }
    }
    (hooks, changed)
}

pub fn reconcile_hooks(old: Option<&str>, hook_cmd: &Path, platform: Platform) -> Option<String> {
    let mut root = parse_object(old).unwrap_or_default();
    let existing = root.get("hooks").and_then(Value::as_object).cloned().unwrap_or_default();
    let (hooks, changed) = reconcile(&existing, hook_cmd, platform);
    if !changed {
        return None;
    }
    root.insert("hooks".into(), Value::Object(hooks));
    Some(pretty_sorted(&root))
}

pub fn hooks_path(home: &Path) -> PathBuf {
    home.join(".grok").join("hooks").join("seahelm.json")
}

pub fn install(home: &Path, hook_cmd: &Path, platform: Platform) -> io::Result<bool> {
    reconcile_file(&hooks_path(home), |old| reconcile_hooks(old, hook_cmd, platform))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOOK: &str = "/Users/x/.local/bin/seahelm-hook";

    fn reconcile_unix(existing: Value) -> (Map, bool) {
        reconcile(existing.as_object().unwrap(), Path::new(HOOK), Platform::Unix)
    }

    fn commands(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g.get("hooks").and_then(Value::as_array))
            .flatten()
            .filter_map(|e| e.get("command").and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    #[test]
    fn observation_hooks_are_installed_as_native_groups() {
        let (hooks, changed) = reconcile_unix(json!({}));
        assert!(changed);
        for event in REQUIRED_EVENTS {
            assert!(hooks.contains_key(event), "{event} should be installed");
        }
        assert!(!hooks.contains_key("CwdChanged"));
        assert_eq!(commands(&hooks["Stop"]), vec![format!("{HOOK} grok")]);
    }

    #[test]
    fn a_user_hook_stays_beside_ours() {
        let user = json!([{"hooks": [{"type": "command", "command": "/usr/local/bin/my-own-hook"}]}]);
        let (hooks, changed) = reconcile_unix(json!({"Stop": user}));
        assert!(changed);
        let cmds = commands(&hooks["Stop"]);
        assert!(cmds.contains(&"/usr/local/bin/my-own-hook".to_string()));
        assert_eq!(cmds.iter().filter(|c| c.contains("seahelm-hook")).count(), 1);
    }
}
