//! Talking to seahelm-core: the status service every client shares
//! (docs/status-core-port.md). The client registers the panes it opens,
//! says which worktree it shows, and reads back each worktree's state.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

/// `$SEAHELM_CORE_SOCKET`, else `~/.config/seahelm/core.sock` (a named
/// pipe on Windows).
pub fn socket() -> PathBuf {
    crate::platform::core_socket()
}

/// `$SEAHELM_CORE_BIN`, then `seahelm-core` on PATH.
fn binary() -> PathBuf {
    crate::platform::tool("seahelm-core", "SEAHELM_CORE_BIN")
}

/// Start the service unless it answers already, and wire the agents'
/// hooks to it (`seahelm-core install-hooks`, idempotent: it leaves hooks
/// that already reach the core alone). Errors are reported, not fatal:
/// without the core the window still works, with no statuses.
pub fn ensure() {
    if call("core.ping", json!({})).is_err() {
        match crate::platform::command(binary()).arg("ensure").status() {
            Ok(s) if s.success() => {}
            Ok(s) => eprintln!("seahelm-gpui: seahelm-core ensure exited {s}"),
            Err(e) => {
                eprintln!("seahelm-gpui: cannot start seahelm-core ({e}); no statuses");
                return;
            }
        }
    }
    match crate::platform::command(binary()).arg("install-hooks").output() {
        Ok(out) if out.status.success() => {}
        Ok(out) => eprintln!("seahelm-gpui: seahelm-core install-hooks: {}", String::from_utf8_lossy(&out.stderr).trim()),
        Err(e) => eprintln!("seahelm-gpui: seahelm-core install-hooks: {e}"),
    }
    ensure_gateway();
}

/// `seahelm-core ensure` alone, for the watchdog: the hooks were wired at
/// the start.
pub fn ensure_core() {
    match crate::platform::command(binary()).arg("ensure").status() {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("seahelm-gpui: seahelm-core ensure exited {s}"),
        Err(e) => eprintln!("seahelm-gpui: cannot start seahelm-core ({e})"),
    }
}

/// Whether anything answers `method` on `path` within two seconds. Any
/// reply counts, an error too: a service answering is all the watchdog asks,
/// and `ensure` would not change it.
pub fn answers(path: &std::path::Path, method: &str) -> bool {
    let Ok(mut stream) = crate::platform::connect(path) else { return false };
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let mut line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}}).to_string();
    line.push('\n');
    if stream.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).is_ok() && serde_json::from_str::<Value>(&reply).is_ok()
}

/// Start seahelm-gateway (web access and Telegram,
/// docs/seahelm-gateway-plan.md) unless it runs already. It does nothing
/// until web access or Telegram is turned on in its settings
/// (`seahelm-gateway call gateway.config.set …`).
pub fn ensure_gateway() {
    let gateway = crate::platform::tool("seahelm-gateway", "SEAHELM_GATEWAY_BIN");
    match crate::platform::command(gateway).arg("ensure").status() {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("seahelm-gpui: seahelm-gateway ensure exited {s}"),
        Err(e) => eprintln!("seahelm-gpui: cannot start seahelm-gateway ({e}); no web access or Telegram"),
    }
}

pub fn call(method: &str, params: Value) -> Result<Value, String> {
    call_at(&socket(), method, params)
}

/// One newline-delimited JSON-RPC call on `path` (the core's socket, or
/// seahelm-gateway's admin one): the result, or the error as text.
pub fn call_at(path: &std::path::Path, method: &str, params: Value) -> Result<Value, String> {
    call_at_for(path, method, params, Duration::from_secs(5))
}

/// `call`, for one that takes a while (`git worktree add`).
pub fn call_slow(method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    call_at_for(&socket(), method, params, timeout)
}

/// How a Files-tree write asked of seahelm-core went (`CoreGit.WriteOutcome`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Done(Option<String>),
    /// The filesystem refused the write (`-32060`): show the message and do
    /// not retry locally.
    Refused(String),
    /// The core is unavailable or does not know this worktree: fall back to
    /// the local filesystem.
    Unavailable,
}

const FS_REFUSED: i64 = -32060;

pub fn call_fs_write(method: &str, params: Value) -> WriteOutcome {
    let Ok(mut stream) = crate::platform::connect(&socket()) else { return WriteOutcome::Unavailable };
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    let Ok(mut line) = serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})) else {
        return WriteOutcome::Unavailable;
    };
    line.push(b'\n');
    if stream.write_all(&line).is_err() {
        return WriteOutcome::Unavailable;
    }
    let mut reply = String::new();
    if BufReader::new(stream).read_line(&mut reply).is_err() {
        return WriteOutcome::Unavailable;
    }
    let Ok(v) = serde_json::from_str::<Value>(&reply) else { return WriteOutcome::Unavailable };
    if let Some(e) = v.get("error") {
        let code = e.get("code").and_then(Value::as_i64);
        let msg = e.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| e.to_string());
        if code == Some(FS_REFUSED) {
            return WriteOutcome::Refused(msg);
        }
        return WriteOutcome::Unavailable;
    }
    let path = v.get("result").and_then(|r| r.get("path")).and_then(Value::as_str).map(str::to_string);
    WriteOutcome::Done(path)
}

fn call_at_for(path: &std::path::Path, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let mut stream = crate::platform::connect(path).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).ok();
    let mut line = serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .map_err(|e| e.to_string())?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(|e| e.to_string())?;
    let mut v: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    if let Some(e) = v.get("error") {
        // The message, as a person reads it; the whole error if it has none.
        return Err(e.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| e.to_string()));
    }
    Ok(v.get_mut("result").map(Value::take).unwrap_or(Value::Null))
}

/// A new worktree off `repo`'s trunk, with `agent` (`claudeCode`, `codex`)
/// started on `task` in a held session (`worktree.create`). Its path.
///
/// In a folder project the core makes no worktree: it starts the agent in
/// the folder itself, in a session named `session` when given (the pane
/// this client is about to add there), and the path is the folder's.
pub fn create_worktree(repo: &str, task: &str, agent: &str, session: Option<&str>) -> Result<String, String> {
    let mut params = json!({"repo_path": repo, "prompt": task, "agent_type": agent});
    if let Some(name) = session {
        params["pane_session_key"] = json!(name);
    }
    let v = call_slow("worktree.create", params, Duration::from_secs(120))?;
    v.get("worktree_path").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "the core gave no path".into())
}

/// End the worktree's sessions and `git worktree remove` it; refused, with
/// nothing ended, while it has uncommitted work. The branch stays
/// (`worktree.delete`).
pub fn delete_worktree(path: &str) -> Result<(), String> {
    call_slow("worktree.delete", json!({"worktree_path": path}), Duration::from_secs(60)).map(|_| ())
}

/// What the core says about one worktree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeState {
    /// The row's title (session summary, else the last prompt), when the
    /// core has one.
    pub title: Option<String>,
    pub status: String,
    pub unseen: bool,
    pub running_since: Option<f64>,
    pub last_activity_at: Option<f64>,
}

/// Every worktree the core has panes in, by path.
pub fn worktrees() -> std::collections::HashMap<String, WorktreeState> {
    let Ok(v) = call("worktree.list", json!({})) else { return Default::default() };
    v.get("worktrees")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let path = w.get("worktree_path")?.as_str()?.to_string();
            Some((
                path,
                WorktreeState {
                    title: w.get("title").and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_string),
                    status: w.get("status").and_then(Value::as_str).unwrap_or("Unknown").to_string(),
                    unseen: w.get("unseen").and_then(Value::as_bool).unwrap_or(false),
                    running_since: w.get("running_since").and_then(Value::as_f64),
                    last_activity_at: w.get("last_activity_at").and_then(Value::as_f64),
                },
            ))
        })
        .collect()
}

/// The event `subscribe` hands over on every (re)connect.
pub const CONNECTED: &str = "core.connected";

/// Follow the core's event stream (`events.subscribe`) on a thread of its
/// own, handing each event to `tx`; reconnects (after the core restarts,
/// say) with a growing pause. Ends when `tx` is closed.
pub fn subscribe(types: &[&str], tx: futures::channel::mpsc::UnboundedSender<Value>) {
    let types: Vec<String> = types.iter().map(|t| t.to_string()).collect();
    let _ = std::thread::Builder::new().name("seahelm-core-events".into()).spawn(move || {
        let mut pause = Duration::from_secs(1);
        while !tx.is_closed() {
            if let Ok(mut stream) = crate::platform::connect(&socket()) {
                let req = json!({"jsonrpc": "2.0", "id": 1, "method": "events.subscribe", "params": {"types": types}});
                let mut line = serde_json::to_vec(&req).unwrap_or_default();
                line.push(b'\n');
                if stream.write_all(&line).is_ok() {
                    pause = Duration::from_secs(1);
                    // Not the core's: says a (re)connect happened, so the
                    // client can tell a restarted core what it lost.
                    if tx.unbounded_send(json!({"type": CONNECTED})).is_err() {
                        return;
                    }
                    // The core pings every 15 s; a minute of silence is a dead core.
                    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
                    for line in BufReader::new(stream).lines() {
                        let Ok(line) = line else { break };
                        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                        let Some(ev) = event_of(v) else { continue };
                        if tx.unbounded_send(ev).is_err() {
                            return;
                        }
                    }
                }
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(30));
        }
    });
}

/// Something waiting on the user (`cards.list`, `cards.changed`): an agent's
/// question or suggestion, a choice on screen, First Mate's asks.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Card {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub pane_session_key: String,
    #[serde(default)]
    pub worktree_path: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub options: Vec<String>,
    /// What to show and tap, in order (ticks and Done on a multi-select).
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub details: Vec<String>,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub fresh_at: f64,
    /// A suggestion its agent marked `[waiting]`.
    #[serde(default)]
    pub waiting: bool,
}

impl Card {
    /// A suggestion that is only a next step on offer, drawn on its line in
    /// the terminal; a waiting one stops someone as a question does, so it
    /// goes in the card strip and is counted.
    pub fn is_offer(&self) -> bool {
        self.kind == "suggestion" && !self.waiting
    }

    pub fn needs_user(&self) -> bool {
        self.kind != "suggestion" || self.waiting
    }

    pub fn is_agent_question(&self) -> bool {
        self.kind == "question" || self.kind == "choice"
    }

    pub fn is_first_mates(&self) -> bool {
        self.kind == "approval" || self.kind == "proposal"
    }

    pub fn detail_for_label(&self, index: usize) -> &str {
        let opt_len = if self.options.is_empty() { self.labels.len() } else { self.options.len() };
        if self.details.len() == opt_len {
            self.details.get(index).map(String::as_str).unwrap_or("")
        } else {
            ""
        }
    }
}

pub fn parse_cards(v: &Value) -> Vec<Card> {
    v.get("cards").and_then(Value::as_array).into_iter().flatten().filter_map(|c| serde_json::from_value(c.clone()).ok()).collect()
}

/// Every card on offer, oldest first; empty without a core.
pub fn cards() -> Vec<Card> {
    call("cards.list", json!({})).map(|v| parse_cards(&v)).unwrap_or_default()
}

/// Answer a card with its `index`th label; the core presses the keys.
pub fn answer_card(id: &str, index: usize) -> Result<(), String> {
    call("cards.answer", json!({"id": id, "index": index})).map(|_| ())
}

/// First Mate as the core reports it (`autopilot.state`), plus whether its
/// seahelmd session is up — it may be the macOS app's, when the core does
/// not own First Mate. None when the core does not answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FirstMate {
    /// The core runs First Mate.
    pub enabled: bool,
    /// off / starting / watching / thinking / needs you / paused.
    pub activity: String,
    pub detail: String,
    pub session_live: bool,
    pub language: Option<String>,
}

pub const FIRST_MATE_SESSION: &str = "seahelm-first-mate";

pub fn first_mate() -> Option<FirstMate> {
    let v = call("autopilot.state", json!({})).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(FirstMate {
        enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        activity: s("activity"),
        detail: s("detail"),
        session_live: seahelmd::client::connect(FIRST_MATE_SESSION).is_ok(),
        language: v.get("language").and_then(Value::as_str).filter(|l| !l.is_empty()).map(str::to_string),
    })
}

/// Turn First Mate on in `config.json` and start its session at once (`autopilot.configure`).
pub fn turn_on_first_mate() -> Result<(), String> {
    call("autopilot.configure", json!({"enabled": true})).map(|_| ())
}

/// Hand a natural-language message to First Mate (`autopilot.say`).
pub fn say_to_first_mate(text: &str) -> Result<(), String> {
    call("autopilot.say", json!({"text": text})).map(|_| ())
}

/// Interrupt First Mate's current turn (`pane.send_keys` Escape).
pub fn interrupt_first_mate() -> Result<(), String> {
    call("pane.send_keys", json!({"pane_id": FIRST_MATE_SESSION, "keys": ["escape"]})).map(|_| ())
}

/// One button returned by `command.run`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandButton {
    pub label: String,
    pub line: String,
}

/// Outcome of `command.run` (`MainWindowController+CoreCommands.swift`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandOutcome {
    pub text: String,
    pub is_error: bool,
    pub select_worktree: Option<String>,
    pub first_mate_prompt: Option<String>,
    pub buttons: Vec<CommandButton>,
}

pub fn parse_command_outcome(outcome: &Value) -> CommandOutcome {
    let select_worktree = outcome.get("binding").and_then(|b| {
        if b.get("first_mate").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        b.get("worktree_path").and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string)
    });
    let first_mate_prompt = outcome
        .get("first_mate")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string);
    let buttons = outcome
        .get("buttons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some(CommandButton {
                label: b.get("label")?.as_str()?.to_string(),
                line: b.get("line")?.as_str()?.to_string(),
            })
        })
        .collect();
    CommandOutcome {
        text: outcome.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
        is_error: outcome.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        select_worktree,
        first_mate_prompt,
        buttons,
    }
}

/// Run a `/command` line in `seahelm-core` (`command.run`).
pub fn run_command_line(text: &str, first_mate_running: bool, bound_pane: Option<&str>) -> Result<CommandOutcome, String> {
    let mut context = json!({
        "desktop": true,
        "first_mate_here": first_mate_running,
    });
    if let Some(key) = bound_pane.filter(|k| !k.is_empty()) {
        context["binding"] = json!({"pane": key});
    }
    let v = call_slow("command.run", json!({"text": text, "context": context}), Duration::from_secs(120))?;
    Ok(parse_command_outcome(&v))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineCardSource {
    pub pane: String,
    pub label: String,
}

/// One row from `message.snapshot` / `message.subscribe` (`core-messages::Message`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineMessage {
    pub seq: u64,
    pub pane_id: String,
    pub pane_session_key: String,
    pub kind: String,
    pub ts: f64,
    pub text: Option<String>,
    pub tool: Option<String>,
    pub detail: Option<String>,
    pub options: Vec<String>,
    pub is_error: bool,
    pub status: Option<String>,
    pub count: u32,
    pub card_id: Option<String>,
    pub card_kind: Option<String>,
    pub source: Option<TimelineCardSource>,
    pub state: Option<String>,
    pub option: Option<String>,
    pub via: Option<String>,
}

pub fn parse_timeline_message(v: &Value) -> Option<TimelineMessage> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(TimelineMessage {
        seq: v.get("seq")?.as_u64()?,
        pane_id: s("pane_id")?,
        pane_session_key: s("pane_session_key").unwrap_or_default(),
        kind: s("kind")?,
        ts: v.get("ts")?.as_f64()?,
        text: s("text"),
        tool: s("tool"),
        detail: s("detail"),
        options: v
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
        is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        status: s("status"),
        count: v.get("count").and_then(Value::as_u64).unwrap_or(1) as u32,
        card_id: s("card_id"),
        card_kind: s("card_kind"),
        source: v.get("source").and_then(Value::as_object).and_then(|src| {
            Some(TimelineCardSource {
                pane: src.get("pane")?.as_str()?.to_string(),
                label: src.get("label")?.as_str()?.to_string(),
            })
        }),
        state: s("state"),
        option: s("option"),
        via: s("via"),
    })
}

/// Snapshot of First Mate's conversation timeline (`message.snapshot`).
pub fn first_mate_messages() -> Vec<TimelineMessage> {
    let Ok(v) = call("message.snapshot", json!({"pane_id": FIRST_MATE_SESSION})) else {
        return Vec::new();
    };
    v.get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_timeline_message)
        .collect()
}

/// Earlier page of First Mate's conversation timeline (`message.history`).
pub fn first_mate_history(before_seq: u64, limit: usize) -> (Vec<TimelineMessage>, bool) {
    let Ok(v) = call(
        "message.history",
        json!({"pane_id": FIRST_MATE_SESSION, "before_seq": before_seq, "limit": limit}),
    ) else {
        return (Vec::new(), false);
    };
    let msgs = v
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_timeline_message)
        .collect();
    let has_more = v.get("has_more").and_then(Value::as_bool).unwrap_or(false);
    (msgs, has_more)
}

#[derive(Clone, Debug)]
pub enum MessageStreamItem {
    Connected,
    Message(TimelineMessage),
}

/// Follow `message.subscribe` on a background thread for First Mate's rows,
/// reconnecting with backoff if `seahelm-core` restarts.
pub fn subscribe_first_mate_messages(tx: futures::channel::mpsc::UnboundedSender<MessageStreamItem>) {
    let _ = std::thread::Builder::new().name("seahelm-core-fm-messages".into()).spawn(move || {
        let mut after: Option<u64> = None;
        let mut pause = Duration::from_secs(1);
        while !tx.is_closed() {
            if let Ok(mut stream) = crate::platform::connect(&socket()) {
                let params = match after {
                    Some(seq) => json!({"after_seq": seq}),
                    None => json!({}),
                };
                let req = json!({"jsonrpc": "2.0", "id": 1, "method": "message.subscribe", "params": params});
                let mut line = serde_json::to_vec(&req).unwrap_or_default();
                line.push(b'\n');
                if stream.write_all(&line).is_ok() {
                    pause = Duration::from_secs(1);
                    if tx.unbounded_send(MessageStreamItem::Connected).is_err() {
                        return;
                    }
                    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
                    for raw in BufReader::new(stream).lines() {
                        let Ok(raw) = raw else { break };
                        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                        if after.is_none() {
                            if let Some(seq) = v.get("result").and_then(|r| r.get("seq")).and_then(Value::as_u64) {
                                after = Some(seq);
                            }
                        }
                        if v.get("method").and_then(Value::as_str) != Some("message") {
                            continue;
                        }
                        let Some(params) = v.get("params") else { continue };
                        if let Some(msg) = parse_timeline_message(params) {
                            after = Some(msg.seq);
                            if msg.pane_id == FIRST_MATE_SESSION || msg.pane_session_key == FIRST_MATE_SESSION {
                                if tx.unbounded_send(MessageStreamItem::Message(msg)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(15));
        }
    });
}

pub fn dismiss_card(id: &str) -> Result<(), String> {
    call("cards.dismiss", json!({"id": id})).map(|_| ())
}

/// The event in one line of the stream: `{"method": "event", "params": {…}}`.
/// Replies and pings are not events.
fn event_of(mut line: Value) -> Option<Value> {
    if line.get("method").and_then(Value::as_str) != Some("event") {
        return None;
    }
    let ev = line.get_mut("params").map(Value::take)?;
    ev.get("type").is_some().then_some(ev)
}

#[cfg(test)]
mod event_tests {
    use super::*;

    #[test]
    fn events_come_in_their_envelope() {
        let line = json!({"jsonrpc": "2.0", "method": "event", "params": {"type": "pane.notice", "seq": 3}});
        assert_eq!(event_of(line).unwrap()["type"], "pane.notice");
        assert!(event_of(json!({"jsonrpc": "2.0", "method": "ping"})).is_none());
        assert!(event_of(json!({"jsonrpc": "2.0", "id": null, "result": {"subscribed": true}})).is_none());
    }
}

/// A worktree's pull request, as the core files it (`pr.list`; the app's
/// `fleet.groups` item `pr` shape).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Pr {
    pub number: u64,
    #[serde(default)]
    pub url: String,
    /// open / draft / merged / closed.
    #[serde(default)]
    pub state: String,
    /// passing / failing / pending, while the PR is live.
    pub checks: Option<String>,
    /// approved / changes_requested / review_required, while live.
    pub review: Option<String>,
}

/// Every known worktree's PR, by path. The core asks GitHub for the
/// worktrees `set_worktrees` lists (and those with panes).
pub fn prs() -> std::collections::HashMap<String, Pr> {
    let Ok(v) = call("pr.list", json!({})) else { return Default::default() };
    v.get("prs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.get("worktree_path")?.as_str()?.to_string();
            let pr: Pr = serde_json::from_value(e.get("pr")?.clone()).ok()?;
            Some((path, pr))
        })
        .collect()
}

/// Tell the core every worktree the fleet shows, so it watches their PRs
/// even where no pane is open.
pub fn set_worktrees(paths: &[String]) {
    let _ = call("worktrees.set", json!({"paths": paths}));
}

/// This window's split trees (`Workspace::core_layouts`), all of them each
/// time, under its own client name: the core keeps each desktop client's
/// layouts apart and serves the macOS app's first (`layout.get`).
pub fn set_layouts(layouts: serde_json::Map<String, Value>) {
    let _ = call("layouts.set", json!({"client": "gpui", "layouts": layouts}));
}

/// One window of a provider's usage (`usage.summary` readouts): "5h", "42%",
/// and how much is used ("ok", "warn", "critical").
#[derive(Clone, Debug, PartialEq)]
pub struct UsageSegment {
    pub label: String,
    pub percent: String,
    pub severity: String,
}

/// A provider's windows that have a reading; providers with none left out.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageReadout {
    pub name: String,
    pub segments: Vec<UsageSegment>,
}

/// Claude's and Codex's rate limits as the core reads them (`usage.summary`);
/// empty when it has nothing, or is not running.
pub fn usage() -> Vec<UsageReadout> {
    let Ok(v) = call("usage.summary", json!({})) else { return Vec::new() };
    parse_usage(&v)
}

pub fn parse_usage(v: &Value) -> Vec<UsageReadout> {
    v.get("readouts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let segments: Vec<UsageSegment> = r
                .get("segments")?
                .as_array()?
                .iter()
                .filter_map(|s| {
                    let percent = s.get("percent_text")?.as_str()?;
                    (percent != "--").then(|| UsageSegment {
                        label: s.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
                        percent: percent.to_string(),
                        severity: s.get("severity").and_then(Value::as_str).unwrap_or("unknown").to_string(),
                    })
                })
                .collect();
            let name = r.get("name").and_then(Value::as_str)?.to_string();
            (!segments.is_empty()).then_some(UsageReadout { name, segments })
        })
        .collect()
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn windows_without_a_reading_are_left_out() {
        let v = json!({"readouts": [
            {"provider": "claude", "name": "Claude", "segments": [
                {"label": "5h", "percent_text": "--", "severity": "unknown"},
                {"label": "7d", "percent_text": "42%", "severity": "ok"}]},
            {"provider": "codex", "name": "Codex", "segments": [
                {"label": "quota", "percent_text": "--", "severity": "unknown"}]}
        ]});
        let r = parse_usage(&v);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "Claude");
        assert_eq!(r[0].segments, vec![UsageSegment { label: "7d".into(), percent: "42%".into(), severity: "ok".into() }]);
        assert!(parse_usage(&json!({})).is_empty());
    }
}

/// What the core knows about one pane (by seahelmd session) that the pane's
/// own corner shows: its `#n`, its agent, where the agent is working, and
/// the Claude session a fork would resume.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaneFacts {
    pub handle: Option<u64>,
    pub agent: String,
    /// The worktree the agent's latest tool call or cwd is in
    /// (`pane.locations`), when the core knows one.
    pub location_worktree: Option<String>,
    /// That worktree is one the pane's agent created itself
    /// (`created_by_agent`), and when the core heard of it (`at`).
    pub location_created: bool,
    pub location_at: f64,
    /// The session a fork resumes (`agent.sessions`, kind `id`), for the
    /// agents that can fork: `fork_agent` is "claude" or "cursor".
    pub fork_session: Option<String>,
    pub fork_agent: String,
    /// The name the user gave the pane (`pane.rename`), on every client.
    pub custom_title: Option<String>,
    /// What clients call the pane: that name, else the agent's title.
    pub display_title: Option<String>,
}

/// Name a pane for every client; an empty title gives it back its own.
pub fn rename_pane(session: &str, title: &str) -> Result<Option<String>, String> {
    let r = call("pane.rename", json!({"pane_id": session, "title": title}))?;
    Ok(r.get("custom_title").and_then(Value::as_str).map(str::to_string))
}

/// A Cursor chat copied into `worktree` for a fork to resume
/// (`agent.fork_chat`): the session id to resume in the destination worktree.
pub fn fork_chat(agent: &str, session_id: &str, worktree: &str, pane_id: Option<&str>) -> Result<String, String> {
    let mut params = json!({"agent": agent, "session_id": session_id, "worktree_path": worktree});
    if let Some(p) = pane_id.filter(|s| !s.is_empty()) {
        params["pane_id"] = json!(p);
    }
    let r = call("agent.fork_chat", params)?;
    r.get("session_id").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "agent.fork_chat answered no session_id".into())
}

/// Every pane's facts, by session: `pane.list`, `pane.locations` and
/// `agent.sessions` in one go. Empty when the core does not answer.
pub fn pane_facts() -> std::collections::HashMap<String, PaneFacts> {
    let mut out: std::collections::HashMap<String, PaneFacts> = Default::default();
    let Ok(list) = call("pane.list", json!({})) else { return out };
    for p in list.get("panes").and_then(Value::as_array).into_iter().flatten() {
        let Some(key) = p.get("pane_session_key").and_then(Value::as_str) else { continue };
        out.insert(
            key.to_string(),
            PaneFacts {
                handle: p.get("handle").and_then(Value::as_u64),
                agent: p.get("agent_type").and_then(Value::as_str).unwrap_or_default().to_string(),
                custom_title: p.get("custom_title").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string),
                display_title: p.get("display_title").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string),
                ..Default::default()
            },
        );
    }
    if let Ok(v) = call("pane.locations", json!({})) {
        for (key, loc) in v.get("locations").and_then(Value::as_object).into_iter().flatten() {
            if let (Some(f), Some(wt)) = (out.get_mut(key), loc.get("worktree").and_then(Value::as_str)) {
                f.location_worktree = Some(wt.to_string());
                f.location_created = loc.get("created_by_agent").and_then(Value::as_bool).unwrap_or(false);
                f.location_at = loc.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            }
        }
    }
    if let Ok(v) = call("agent.sessions", json!({})) {
        for (key, r) in v.get("agent_sessions").and_then(Value::as_object).into_iter().flatten() {
            let agent = r.get("agent").and_then(Value::as_str).unwrap_or_default();
            let forks = matches!(agent, "claude" | "cursor" | "grok" | "antigravity") && r.get("kind").and_then(Value::as_str) == Some("id");
            if let (true, Some(f), Some(id)) = (forks, out.get_mut(key), r.get("session_id").and_then(Value::as_str)) {
                f.fork_session = Some(id.to_string());
                f.fork_agent = agent.to_string();
            }
        }
    }
    out
}

/// `seahelm-core install-hooks` again, for the Settings page: what it said.
pub fn install_hooks() -> Result<String, String> {
    let out = crate::platform::command(binary()).arg("install-hooks").output().map_err(|e| e.to_string())?;
    let said = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if out.status.success() {
        let text = said(&out.stdout);
        Ok(if text.is_empty() { "Hooks are in place.".into() } else { text })
    } else {
        Err(said(&out.stderr))
    }
}
