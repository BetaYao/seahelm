//! `~/.config/seahelm/config.json`, the settings the macOS app writes and
//! seahelm-core reads (it re-reads them as it goes, so a change applies
//! without a restart). This client reads and writes only the keys its
//! Settings page offers; every other key is kept exactly as found, since
//! the app keeps much more in the same file.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

use serde_json::{Map, Value};

/// Held across every read-merge-write of the file, so two writers (the
/// Settings page on the UI thread, `later`'s worker) never interleave.
static WRITING: Mutex<()> = Mutex::new(());

type Job = Box<dyn FnOnce() + Send>;

/// Run `job` off the UI thread, after every job queued before it: one worker,
/// so writes to the same file land in the order they were asked for.
pub fn later(job: impl FnOnce() + Send + 'static) {
    static QUEUE: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::spawn(move || {
            for job in rx {
                job();
            }
        });
        Mutex::new(tx)
    });
    if let Ok(tx) = queue.lock() {
        let _ = tx.send(Box::new(job));
    }
}

/// `set`, queued behind earlier writes (`later`).
pub fn set_later(key: &'static str, value: Value) {
    later(move || {
        if let Err(e) = set(key, value) {
            eprintln!("seahelm-gpui: {key}: {e}");
        }
    });
}

fn path() -> std::path::PathBuf {
    crate::platform::config_dir().join("config.json")
}

/// The file as an object; empty when missing or not an object.
pub fn read() -> Map<String, Value> {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn flag(key: &str) -> bool {
    flag_or(key, false)
}

/// `flag`, for a key that is on unless set off (`auto_fork_panes`).
pub fn flag_or(key: &str, default: bool) -> bool {
    read().get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// Set one key, keeping the rest. Refuses to touch a file that is there
/// but does not parse, rather than replace it with one key.
pub fn set(key: &str, value: Value) -> Result<(), String> {
    write_merged(|current| merged(current, key, value))
}

/// Set (or remove, when `value` is `Value::Null`) one key inside a top-level
/// JSON object (`section`), keeping sibling keys and the rest of the file.
pub fn set_in(section: &str, key: &str, value: Value) -> Result<(), String> {
    write_merged(|current| merged_in(current, section, key, value))
}

fn write_merged(merge: impl FnOnce(Option<&str>) -> Result<String, String>) -> Result<(), String> {
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let p = path();
    let current = std::fs::read_to_string(&p).ok();
    let text = merge(current.as_deref()).map_err(|e| format!("{}: {e}", p.display()))?;
    std::fs::create_dir_all(crate::platform::config_dir()).map_err(|e| e.to_string())?;
    // Written beside and moved over, so a reader never sees half a file.
    let tmp = p.with_extension("json.gpui-tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

/// The file's text with `key` set: everything else as it was.
fn merged(current: Option<&str>, key: &str, value: Value) -> Result<String, String> {
    let mut obj = parse_root(current)?;
    obj.insert(key.to_string(), value);
    serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())
}

/// The file's text with `section.key` set (or removed if `Value::Null`).
fn merged_in(current: Option<&str>, section: &str, key: &str, value: Value) -> Result<String, String> {
    let mut obj = parse_root(current)?;
    let entry = obj.entry(section.to_string()).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(sub) = entry {
        if value.is_null() {
            sub.remove(key);
        } else {
            sub.insert(key.to_string(), value);
        }
    }
    serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())
}

fn parse_root(current: Option<&str>) -> Result<Map<String, Value>, String> {
    match current {
        Some(text) if !text.trim().is_empty() => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err("not a JSON object; not changed".into()),
        },
        _ => Ok(Map::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::{merged, merged_in};
    use serde_json::{json, Value};

    #[test]
    fn queued_writes_run_in_the_order_asked() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::new()));
        for i in 0..50 {
            let seen = seen.clone();
            super::later(move || seen.lock().unwrap().push(i));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        super::later(move || tx.send(()).unwrap());
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(*seen.lock().unwrap(), (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn setting_one_key_keeps_the_rest() {
        let before = r#"{"theme_mode": "dark", "telegram": {"bot_token": "x"}, "autopilot_enabled": false}"#;
        let after: Value = serde_json::from_str(&merged(Some(before), "autopilot_enabled", json!(true)).unwrap()).unwrap();
        assert_eq!(after["autopilot_enabled"], true);
        assert_eq!(after["telegram"]["bot_token"], "x");
        assert_eq!(after["theme_mode"], "dark");
        // No file yet: just the key.
        let fresh: Value = serde_json::from_str(&merged(None, "agent_yolo", json!(true)).unwrap()).unwrap();
        assert_eq!(fresh, json!({"agent_yolo": true}));
        // A file that does not parse is left alone.
        assert!(merged(Some("{oops"), "agent_yolo", json!(true)).is_err());
        assert!(merged(Some("[1]"), "agent_yolo", json!(true)).is_err());
    }

    #[test]
    fn setting_nested_key_preserves_siblings() {
        let before = r#"{"auto_update": {"enabled": true, "check_interval_hours": 6}, "theme_mode": "dark"}"#;
        let after: Value = serde_json::from_str(&merged_in(Some(before), "auto_update", "skipped_version", json!("2.0.99")).unwrap()).unwrap();
        assert_eq!(after["auto_update"]["enabled"], true);
        assert_eq!(after["auto_update"]["check_interval_hours"], 6);
        assert_eq!(after["auto_update"]["skipped_version"], "2.0.99");
        assert_eq!(after["theme_mode"], "dark");

        // Null removes the key while preserving siblings.
        let cleared: Value = serde_json::from_str(&merged_in(Some(&after.to_string()), "auto_update", "skipped_version", Value::Null).unwrap()).unwrap();
        assert!(cleared["auto_update"].get("skipped_version").is_none());
        assert_eq!(cleared["auto_update"]["check_interval_hours"], 6);

        // Fresh file creates the section object.
        let fresh: Value = serde_json::from_str(&merged_in(None, "auto_update", "enabled", json!(false)).unwrap()).unwrap();
        assert_eq!(fresh, json!({"auto_update": {"enabled": false}}));
    }
}
