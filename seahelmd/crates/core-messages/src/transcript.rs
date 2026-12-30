//! An agent's prose, read from its own transcript as the file grows
//! (`AgentTranscriptTail.swift`). Hooks carry tool calls and the turn's
//! final message, but not what the agent writes between tool calls — the
//! part that says what it is doing and why. Claude Code and Codex append
//! every message to a JSONL transcript whose path comes with each hook.
//! Cursor Agent keeps ordered JSON messages behind a protobuf root in its
//! SQLite chat store; tool hooks trigger read-only reads of that store.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};

use serde_json::Value;

use seahelm_core_hooks::suggest::strip_sentinel;
use seahelm_core_hooks::cursor_store::{self, Message as CursorMessage};
use seahelm_core_types::Timestamp;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Visible thinking or a reasoning summary, rather than what it says.
    pub thinking: bool,
    pub text: String,
    pub timestamp: Option<Timestamp>,
    /// A slash command the agent ran itself, with what it printed: `text` is
    /// the command line as typed.
    pub command: Option<CommandRun>,
}

/// A command Claude Code ran without the model (`/context`, `/model`), as
/// its transcript records it: the command, then its output once it is done
/// (a picker's only when it closes). Commands that expand into a prompt
/// (a skill, a custom command) record no output and are no run: their turn
/// reaches the timeline the usual way.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandRun {
    pub name: String,
    /// What it printed, escape codes stripped; empty when nothing (`/clear`).
    pub output: String,
    /// `output` is markdown (Claude Code's own rendering of a report, such as
    /// `/context`'s table) rather than terminal text.
    pub markdown: bool,
    pub error: bool,
}

/// The model an agent last answered with, as its transcript names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    /// Codex's reasoning effort (`low` … `xhigh`); Claude Code writes none.
    pub effort: Option<String>,
}

pub struct Tail {
    /// How much of a transcript seen for the first time is read: a long
    /// session is not replayed, only its recent end newer than `since`.
    first_read: u64,
    offsets: HashMap<String, u64>,
    /// Bytes already consumed from each transcript, so a rewrite that only
    /// drops a trailing line can be told from a different shorter file.
    prefixes: HashMap<String, Vec<u8>>,
    /// The latest model each transcript named, kept across reads: Codex names
    /// it once a turn, so most reads see none.
    models: HashMap<String, Model>,
    /// A command whose output has not been written yet (a picker still open),
    /// per transcript: `(command line, name, timestamp)`.
    pending_commands: HashMap<String, (String, String, Option<Timestamp>)>,
}

/// Byte offset just past the leading lines `old` and `new` still share.
/// A Grok rewrite keeps those lines and changes the tail.
fn common_line_end(old: &[u8], new: &[u8]) -> u64 {
    let mut old_rest = old;
    let mut new_rest = new;
    let mut end = 0u64;
    loop {
        let Some(old_nl) = old_rest.iter().position(|&b| b == b'\n') else { break };
        let Some(new_nl) = new_rest.iter().position(|&b| b == b'\n') else { break };
        if old_rest[..=old_nl] != new_rest[..=new_nl] {
            break;
        }
        end += new_nl as u64 + 1;
        old_rest = &old_rest[old_nl + 1..];
        new_rest = &new_rest[new_nl + 1..];
    }
    end
}

/// Cursor uses a root-list position and blob hash rather than its non-unique
/// message ids. Checkpoints can be persisted per pane across core restarts.
#[derive(Default)]
pub struct CursorTail {
    seen: HashMap<String, String>,
    checkpoints: HashMap<String, cursor_store::Checkpoint>,
}

impl CursorTail {
    /// New visible assistant prose in this Cursor chat, in chat-store order.
    /// On a first read, start after the latest user message so a resumed chat
    /// does not replay its earlier turns. A SessionStart takes a baseline at
    /// the current end when the store already contains history.
    pub fn new_prose(&mut self, chats_root: &std::path::Path, cwd: &str, chat_id: &str, session_start: bool) -> Vec<Entry> {
        let key = format!("{cwd}\0{chat_id}");
        let Some(batch) = cursor_store::read_incremental(chats_root, cwd, chat_id, self.checkpoints.get(&key)) else { return Vec::new() };
        let first = !self.checkpoints.contains_key(&key);
        if let Some(checkpoint) = batch.checkpoint { self.checkpoints.insert(key.clone(), checkpoint); }
        if first { self.advance(&key, &batch.messages, session_start) }
        else { batch.messages.iter().filter_map(cursor_message_prose).collect() }
    }

    pub fn restore(&mut self, path: &std::path::Path) {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(&bytes) {
                for (key, value) in values {
                    if let (Some(position), Some(hash)) = (value["position"].as_u64(), value["hash"].as_str()) {
                        self.checkpoints.insert(key, cursor_store::Checkpoint { position: position as usize, hash: hash.into() });
                    }
                }
            }
        }
    }

    pub fn persist(&self, path: &std::path::Path) {
        if self.checkpoints.is_empty() { return; }
        let values: std::collections::BTreeMap<String, Value> = self.checkpoints.iter().map(|(key, cp)| (key.clone(), serde_json::json!({"position": cp.position, "hash": cp.hash}))).collect();
        let body = serde_json::to_string(&values).unwrap_or_default();
        if std::fs::read_to_string(path).ok().as_deref() == Some(body.as_str()) { return; }
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        let temporary = path.with_extension("tmp");
        if std::fs::write(&temporary, body).is_ok() { let _ = std::fs::rename(temporary, path); }
    }

    fn advance(&mut self, key: &str, messages: &[CursorMessage], session_start: bool) -> Vec<Entry> {
        let start = if let Some(last_id) = self.seen.get(key) {
            messages.iter().rposition(|message| &message.id == last_id).map(|i| i + 1).unwrap_or_else(|| {
                messages.iter().rposition(|message| message.role == "user").map(|i| i + 1).unwrap_or(messages.len())
            })
        } else if session_start {
            messages.len()
        } else {
            messages.iter().rposition(|message| message.role == "user").map(|i| i + 1).unwrap_or(messages.len())
        };
        if let Some(last) = messages.last() {
            self.seen.insert(key.to_string(), last.id.clone());
        }
        messages[start..].iter().filter_map(cursor_message_prose).collect()
    }
}

impl Default for Tail {
    fn default() -> Self {
        Self::new(256_000)
    }
}

impl Tail {
    pub fn new(first_read: u64) -> Self {
        Tail { first_read, offsets: HashMap::new(), prefixes: HashMap::new(), models: HashMap::new(), pending_commands: HashMap::new() }
    }

    /// The model `path` last named, as of the last `new_prose` for it.
    pub fn model(&self, path: &str) -> Option<&Model> {
        self.models.get(path)
    }

    /// Whether this transcript has already been read in this process, or
    /// restored from a checkpoint written by the last one.
    pub fn knows(&self, path: &str) -> bool {
        self.offsets.contains_key(path)
    }

    pub fn persist(&self, path: &std::path::Path) {
        if self.offsets.is_empty() {
            return;
        }
        let mut values = serde_json::Map::new();
        for (transcript, offset) in &self.offsets {
            let prefix = self.prefixes.get(transcript).cloned().unwrap_or_default();
            let prefix = String::from_utf8(prefix).unwrap_or_default();
            values.insert(transcript.clone(), serde_json::json!({"offset": offset, "prefix": prefix}));
        }
        let body = serde_json::Value::Object(values).to_string();
        if std::fs::read_to_string(path).ok().as_deref() == Some(body.as_str()) {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let temporary = path.with_extension("tmp");
        if std::fs::write(&temporary, body).is_ok() {
            let _ = std::fs::rename(temporary, path);
        }
    }

    pub fn restore(&mut self, path: &std::path::Path) {
        let Ok(bytes) = std::fs::read(path) else { return };
        let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(&bytes) else { return };
        for (transcript, value) in values {
            let Some(offset) = value["offset"].as_u64() else { continue };
            let Some(prefix) = value["prefix"].as_str() else { continue };
            self.offsets.insert(transcript.clone(), offset);
            self.prefixes.insert(transcript, prefix.as_bytes().to_vec());
        }
    }

    fn remember(&mut self, path: &str, offset: u64) {
        self.offsets.insert(path.into(), offset);
        if let Ok(bytes) = std::fs::read(path) {
            let end = (offset as usize).min(bytes.len());
            self.prefixes.insert(path.into(), bytes[..end].to_vec());
        }
    }

    /// Prose appended to `path` since the last call for it, in file order.
    /// The first call for a path returns only entries stamped after `since`.
    /// Grok rewrites the transcript in place: it may drop a trailing line, or
    /// replace that line with a different shorter one. Those lines carry no
    /// timestamp, so treating the rewrite as a first read would replay the
    /// conversation. Lines that are still the same as the last read are
    /// skipped, and only the rewritten tail is read. A file that shares no
    /// leading lines with the last read is a replacement and is read from
    /// its start.
    pub fn new_prose(&mut self, path: &str, since: Timestamp) -> Vec<Entry> {
        let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
        let Ok(size) = f.seek(SeekFrom::End(0)) else { return Vec::new() };
        let mut previous = self.offsets.get(path).copied();
        if previous.is_some() {
            if let (Some(prefix), Ok(bytes)) = (self.prefixes.get(path), std::fs::read(path)) {
                if !bytes.starts_with(prefix) {
                    previous = Some(common_line_end(prefix, &bytes));
                }
            }
        }
        let known = previous.filter(|o| *o <= size);
        let start = known.unwrap_or(size.saturating_sub(self.first_read));
        if start >= size {
            self.remember(path, size);
            return Vec::new();
        }
        let mut data = Vec::with_capacity((size - start) as usize);
        if f.seek(SeekFrom::Start(start)).is_err() || f.take(size - start).read_to_end(&mut data).is_err() {
            return Vec::new();
        }
        let Some(last_newline) = data.iter().rposition(|&b| b == b'\n') else {
            // Nothing complete yet: a line still being written is read next time.
            self.remember(path, start);
            return Vec::new();
        };
        self.remember(path, start + last_newline as u64 + 1);
        let mut body = &data[..last_newline];
        if known.is_none() && start > 0 {
            // The window began mid-line.
            match body.iter().position(|&b| b == b'\n') {
                Some(cut) => body = &body[cut + 1..],
                None => return Vec::new(),
            }
        }
        let mut entries: Vec<Entry> = Vec::new();
        // A line with no timestamp (Grok's transcripts) is kept: the first
        // read is already bounded to the file's recent end, a later read is
        // only what was appended, and a rewrite that shrank the file is
        // not read again. Antigravity writes integer-second `created_at`
        // timestamps (`T.00`), while `since` from a same-second hook carries
        // sub-second precision (`T.79`), so accept whole-second entries in the
        // same second as `since`.
        let fresh = |t: Option<Timestamp>| {
            known.is_some()
                || t.map_or(true, |t| t > since || (t.fract() == 0.0 && since > t && since - t < 1.0))
        };
        let mut last_was_output = false;
        for line in body.split(|&b| b == b'\n') {
            let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
            if let Some(m) = model(&v) {
                self.models.insert(path.into(), m);
            }
            let timestamp = v.get("timestamp").and_then(Value::as_str).and_then(parse_iso8601);
            match local_command(&v) {
                Some(Local::Started { line, name }) => {
                    self.pending_commands.insert(path.into(), (line, name, timestamp));
                    last_was_output = false;
                    continue;
                }
                Some(Local::Output { text, error }) => {
                    last_was_output = false;
                    if let Some((line, name, at)) = self.pending_commands.remove(path) {
                        if fresh(timestamp.or(at)) {
                            entries.push(Entry {
                                text: line,
                                timestamp: timestamp.or(at),
                                command: Some(CommandRun { name, output: text, markdown: false, error }),
                                ..Entry::default()
                            });
                            last_was_output = true;
                        }
                    }
                    continue;
                }
                Some(Local::Report(markdown)) => {
                    // Claude Code's markdown of the report it just printed.
                    if last_was_output {
                        if let Some(run) = entries.last_mut().and_then(|e| e.command.as_mut()) {
                            run.output = markdown;
                            run.markdown = true;
                        }
                    }
                    last_was_output = false;
                    continue;
                }
                Some(Local::Unknown(name)) => {
                    self.pending_commands.remove(path);
                    if fresh(timestamp) {
                        entries.push(Entry {
                            text: format!("/{name}"),
                            timestamp,
                            command: Some(CommandRun { name, output: "Unknown command".into(), markdown: false, error: true }),
                            ..Entry::default()
                        });
                    }
                    last_was_output = false;
                    continue;
                }
                None => {}
            }
            last_was_output = false;
            if let Some(e) = prose_value(&v).filter(|e| fresh(e.timestamp)) {
                entries.push(e);
            }
        }
        entries
    }
}

/// What a transcript line says about a local command.
enum Local {
    /// `<command-name>/x</command-name>…<command-args>…`: typed, not done yet.
    Started { line: String, name: String },
    /// `<local-command-stdout>…` (or `-stderr`): what it printed.
    Output { text: String, error: bool },
    /// A markdown rendering of the report just printed (an `isMeta` user line
    /// starting with a heading).
    Report(String),
    /// `Unknown command: /x`.
    Unknown(String),
}

/// Claude Code writes these as `system` lines (`subtype: local_command` /
/// `informational`), and wrote them as `user` lines before that.
fn local_command(v: &Value) -> Option<Local> {
    let ty = v.get("type").and_then(Value::as_str)?;
    if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = match ty {
        "system" => v.get("content").and_then(Value::as_str)?,
        "user" => v.pointer("/message/content").and_then(Value::as_str)?,
        _ => return None,
    };
    let meta = v.get("isMeta").and_then(Value::as_bool) == Some(true);
    if ty == "system" && v.get("subtype").and_then(Value::as_str) == Some("informational") {
        let name = content.strip_prefix("Unknown command: /")?;
        let name = name.split_whitespace().next()?;
        return Some(Local::Unknown(name.to_string()));
    }
    if let Some(name) = between(content, "<command-name>", "</command-name>") {
        let name = name.trim().trim_start_matches('/').to_string();
        if name.is_empty() || meta {
            return None;
        }
        let args = between(content, "<command-args>", "</command-args>").unwrap_or("").trim();
        let line = if args.is_empty() { format!("/{name}") } else { format!("/{name} {args}") };
        return Some(Local::Started { line, name });
    }
    for (tag, error) in [("local-command-stdout", false), ("local-command-stderr", true)] {
        if let Some(text) = between(content, &format!("<{tag}>"), &format!("</{tag}>")) {
            return Some(Local::Output { text: strip_ansi(text).trim().to_string(), error });
        }
    }
    if ty == "user" && meta && content.starts_with("## ") {
        return Some(Local::Report(content.trim().to_string()));
    }
    None
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = s.find(open)? + open.len();
    let end = s[start..].find(close)? + start;
    Some(&s[start..end])
}

/// Terminal text without its escape sequences (CSI colours, OSC titles).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.peek() == Some(&'\\')) {
                        if c == '\u{1b}' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn cursor_message_prose(message: &CursorMessage) -> Option<Entry> {
    if message.role != "assistant" {
        return None;
    }
    let text = match &message.content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(str::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let text = strip_sentinel(&text);
    let text = text.trim();
    (!text.is_empty()).then(|| Entry { text: text.to_string(), ..Entry::default() })
}

/// The prose in one transcript line, if any.
///
/// Claude Code: `{"type":"assistant","message":{"content":[{"type":"text"|"thinking",…}]}}`;
/// Codex: `{"type":"response_item","payload":{"type":"message","role":"assistant",
/// "content":[{"type":"output_text",…}]}}` or `{"payload":{"type":"reasoning","summary":[…]}}`.
/// A subagent's lines (`isSidechain`) are its own conversation.
pub fn prose(line: &[u8]) -> Option<Entry> {
    prose_value(&serde_json::from_slice(line).ok()?)
}

/// The model one transcript line names, if any. Claude Code: an assistant
/// line's `message.model` (not a subagent's, and not `<synthetic>`, which it
/// writes for replies it made up itself, such as an interrupted turn).
/// Codex: `{"type":"turn_context","payload":{"model":…,"effort":…}}`.
pub fn model(v: &Value) -> Option<Model> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    match v.get("type").and_then(Value::as_str) {
        Some("assistant") if v.get("isSidechain").and_then(Value::as_bool) != Some(true) => {
            let name = text(v.pointer("/message/model")).filter(|n| !n.starts_with('<'))?;
            Some(Model { name, effort: None })
        }
        Some("turn_context") => {
            let p = v.get("payload")?;
            Some(Model { name: text(p.get("model"))?, effort: text(p.get("effort")) })
        }
        Some("PLANNER_RESPONSE") => Some(Model { name: text(v.get("model"))?, effort: None }),
        _ => None,
    }
}

fn prose_value(v: &Value) -> Option<Entry> {
    let texts = |arr: Option<&Value>, ty: &str, key: &str| -> Vec<String> {
        arr.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|b| ty.is_empty() || b.get("type").and_then(Value::as_str) == Some(ty))
            .filter_map(|b| b.get(key).and_then(Value::as_str).map(str::to_string))
            .collect()
    };
    let (said, thought) = match v.get("type").and_then(Value::as_str) {
        Some("assistant") if v.get("isSidechain").and_then(Value::as_bool) != Some(true) => {
            let content = v.pointer("/message/content");
            (texts(content, "text", "text"), texts(content, "thinking", "thinking"))
        }
        // Grok: `{"role":"assistant","message":{"content":[{"type":"text"|"thinking",…}]}}`
        None if v.get("role").and_then(Value::as_str) == Some("assistant") => {
            let content = v.pointer("/message/content");
            (texts(content, "text", "text"), texts(content, "thinking", "thinking"))
        }
        Some("response_item") => {
            let p = v.get("payload")?;
            match p.get("type").and_then(Value::as_str) {
                Some("message") if p.get("role").and_then(Value::as_str) == Some("assistant") => {
                    (texts(p.get("content"), "output_text", "text"), Vec::new())
                }
                Some("reasoning") => (Vec::new(), texts(p.get("summary"), "", "text")),
                _ => return None,
            }
        }
        Some("PLANNER_RESPONSE") => {
            let said = v.get("content").and_then(Value::as_str).map(str::to_string).into_iter().collect();
            let thought = v.get("thinking").and_then(Value::as_str).map(str::to_string).into_iter().collect();
            (said, thought)
        }
        _ => return None,
    };
    let timestamp = v
        .get("timestamp")
        .or_else(|| v.get("created_at"))
        .and_then(Value::as_str)
        .and_then(parse_iso8601);
    // The same cleaning the Stop hook's final message gets, so the two compare equal.
    let text = strip_sentinel(&said.join("\n"));
    if !text.is_empty() {
        return Some(Entry { text, timestamp, ..Entry::default() });
    }
    let thinking = thought.join("\n").trim().to_string();
    (!thinking.is_empty()).then_some(Entry { thinking: true, text: thinking, timestamp, ..Entry::default() })
}

/// `2026-11-03T09:30:00.123Z` or with a `±hh:mm` offset → Unix seconds.
pub fn parse_iso8601(s: &str) -> Option<Timestamp> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, mo, da): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let (time, offset) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0)
    } else {
        let i = rest.rfind(['+', '-'])?;
        let (t, z) = rest.split_at(i);
        let sign = if z.starts_with('-') { -1 } else { 1 };
        let (h, m) = z[1..].split_once(':')?;
        (t, sign * (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60))
    };
    let mut t = time.split(':');
    let (h, mi): (i64, i64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    let sec: f64 = t.next()?.parse().ok()?;
    // Days from civil (Howard Hinnant).
    let (yy, mm) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 - offset) as f64 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    struct File(tempfile::NamedTempFile);

    impl File {
        fn new() -> Self {
            File(tempfile::NamedTempFile::new().unwrap())
        }
        fn path(&self) -> String {
            self.0.path().to_string_lossy().into()
        }
        fn write(&mut self, s: &str) {
            self.0.as_file_mut().write_all(s.as_bytes()).unwrap();
        }
    }

    fn stamp(secs: i64) -> String {
        // 1970-01-01T00:16:40.000Z style, enough for the tests.
        format!("1970-01-01T{:02}:{:02}:{:02}.000Z", secs / 3600, secs / 60 % 60, secs % 60)
    }

    fn claude(blocks: Value, at: i64, sidechain: bool) -> String {
        json!({"type": "assistant", "isSidechain": sidechain, "timestamp": stamp(at), "message": {"role": "assistant", "content": blocks}}).to_string()
    }

    fn say(text: &str, at: i64) -> String {
        claude(json!([{"type": "text", "text": text}]), at, false)
    }

    fn texts(e: &[Entry]) -> Vec<&str> {
        e.iter().map(|x| x.text.as_str()).collect()
    }

    fn cursor_message(fixture: &str) -> CursorMessage {
        let value: Value = serde_json::from_str(fixture).unwrap();
        CursorMessage {
            id: value["id"].as_str().unwrap().to_string(),
            role: value["role"].as_str().unwrap().to_string(),
            content: value["content"].clone(),
        }
    }

    #[test]
    fn cursor_checkpoint_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint");
        let mut tail = CursorTail::default();
        tail.checkpoints.insert("pane/chat".into(), cursor_store::Checkpoint { position: 20, hash: "ab".repeat(32) });
        tail.persist(&path);
        let mut restarted = CursorTail::default();
        restarted.restore(&path);
        assert_eq!(restarted.checkpoints, tail.checkpoints);
    }

    #[test]
    fn unchanged_cursor_checkpoint_does_not_replace_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint");
        let mut tail = CursorTail::default();
        tail.checkpoints.insert("chat".into(), cursor_store::Checkpoint { position: 1, hash: "ab".repeat(32) });
        tail.persist(&path);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        tail.persist(&path);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn reads_claude_prose_between_tool_calls_in_order() {
        let mut f = File::new();
        let lines = [
            json!({"type": "user", "timestamp": stamp(999), "message": {"role": "user", "content": "fix it"}}).to_string(),
            claude(json!([{"type": "thinking", "thinking": "", "signature": "redacted"}]), 1000, false),
            say("先看一下是怎么消失的。", 1000),
            claude(json!([{"type": "tool_use", "name": "Bash", "input": {}}]), 1000, false),
            say("找到了根源。", 1001),
        ];
        f.write(&(lines.join("\n") + "\n"));
        assert_eq!(texts(&Tail::default().new_prose(&f.path(), 0.0)), ["先看一下是怎么消失的。", "找到了根源。"]);
    }

    #[test]
    fn reads_grok_prose_from_role_assistant_lines() {
        let mut f = File::new();
        let lines = [
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "fix it"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "先看一下是怎么消失的。"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {}}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "找到了根源。"}]}}).to_string(),
        ];
        f.write(&(lines.join("\n") + "\n"));
        // Live Grok lines carry no `timestamp`; a first read still has to
        // return them, including when `since` is the pane's last timeline time.
        assert_eq!(texts(&Tail::default().new_prose(&f.path(), 0.0)), ["先看一下是怎么消失的。", "找到了根源。"]);
        let mut f = File::new();
        f.write(&(lines.join("\n") + "\n"));
        assert_eq!(texts(&Tail::default().new_prose(&f.path(), 1_700_000_000.0)), ["先看一下是怎么消失的。", "找到了根源。"]);
    }

    #[test]
    fn grok_rewrite_that_shrinks_does_not_replay_prose() {
        // Grok rewrites the whole transcript and sometimes drops the last
        // line, so the file gets shorter. Those lines carry no timestamp, so
        // treating the shrink as a first read would replay every earlier reply.
        let kept = [
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "fix it"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "先看一下是怎么消失的。"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "找到了根源。"}]}}).to_string(),
        ];
        let transient = json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {}}]}}).to_string();
        let mut f = File::new();
        f.write(&(kept.join("\n") + "\n" + &transient + "\n"));
        let mut tail = Tail::default();
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["先看一下是怎么消失的。", "找到了根源。"]);

        std::fs::write(f.0.path(), kept.join("\n") + "\n").unwrap();
        assert!(
            tail.new_prose(&f.path(), 0.0).is_empty(),
            "a shorter rewrite must not replay prose already read"
        );

        let next = json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "接着改。"}]}}).to_string();
        std::fs::write(f.0.path(), kept.join("\n") + "\n" + &next + "\n").unwrap();
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["接着改。"]);
    }

    #[test]
    fn grok_rewrite_that_replaces_the_last_line_does_not_replay_prose() {
        // Grok rewrites the transcript in place. The last tool line can come
        // back shorter and different, so the file shrinks without being a
        // prefix of what was already read. Those earlier lines carry no
        // timestamp, and reading them again replays the conversation.
        let kept = [
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "fix it"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "先看一下是怎么消失的。"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "找到了根源。"}]}}).to_string(),
        ];
        let long_tool = json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Shell", "input": {"command": "python3 - <<'PY'\nprint('a long command that makes this line longer')\nPY"}}]}}).to_string();
        let short_tool = json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"path": "/tmp/log.txt"}}]}}).to_string();
        let mut f = File::new();
        f.write(&(kept.join("\n") + "\n" + &long_tool + "\n"));
        let mut tail = Tail::default();
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["先看一下是怎么消失的。", "找到了根源。"]);

        std::fs::write(f.0.path(), kept.join("\n") + "\n" + &short_tool + "\n").unwrap();
        assert!(
            tail.new_prose(&f.path(), 0.0).is_empty(),
            "replacing the last line must not replay prose already read"
        );

        let next = json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "接着改。"}]}}).to_string();
        std::fs::write(f.0.path(), kept.join("\n") + "\n" + &short_tool + "\n" + &next + "\n").unwrap();
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["接着改。"]);
    }

    #[test]
    fn grok_tail_survives_restart_without_replaying_prose() {
        // Core restart drops the in-memory Tail. Grok lines carry no
        // timestamp, so a first read after that restart replays the recent
        // window onto a timeline that already has it.
        let kept = [
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "fix it"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "先看一下是怎么消失的。"}]}}).to_string(),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "找到了根源。"}]}}).to_string(),
        ];
        let long_tool = json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Shell", "input": {"command": "python3 - <<'PY'\nprint('a long command that makes this line longer')\nPY"}}]}}).to_string();
        let short_tool = json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"path": "/tmp/log.txt"}}]}}).to_string();
        let mut f = File::new();
        f.write(&(kept.join("\n") + "\n" + &long_tool + "\n"));
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = dir.path().join("tails.json");
        let mut tail = Tail::default();
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["先看一下是怎么消失的。", "找到了根源。"]);
        tail.persist(&checkpoint);

        let mut restarted = Tail::default();
        restarted.restore(&checkpoint);
        assert!(
            restarted.new_prose(&f.path(), 0.0).is_empty(),
            "a restarted tail must not replay prose already read"
        );

        std::fs::write(f.0.path(), kept.join("\n") + "\n" + &short_tool + "\n").unwrap();
        assert!(
            restarted.new_prose(&f.path(), 0.0).is_empty(),
            "a restarted tail must not replay prose after Grok replaces the last line"
        );

        let next = json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "接着改。"}]}}).to_string();
        std::fs::write(f.0.path(), kept.join("\n") + "\n" + &short_tool + "\n" + &next + "\n").unwrap();
        assert_eq!(texts(&restarted.new_prose(&f.path(), 0.0)), ["接着改。"]);
    }

    #[test]
    fn only_what_was_appended_since_the_last_read() {
        let mut f = File::new();
        let mut tail = Tail::default();
        f.write(&(say("one", 1000) + "\n"));
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["one"]);
        assert!(tail.new_prose(&f.path(), 0.0).is_empty());
        f.write(&(say("two", 1001) + "\n"));
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["two"]);
    }

    #[test]
    fn a_line_still_being_written_waits_for_its_newline() {
        let mut f = File::new();
        let mut tail = Tail::default();
        let line = say("partial", 1000);
        f.write(&line[..20]);
        assert!(tail.new_prose(&f.path(), 0.0).is_empty());
        f.write(&(line[20..].to_string() + "\n"));
        assert_eq!(texts(&tail.new_prose(&f.path(), 0.0)), ["partial"]);
    }

    #[test]
    fn first_read_skips_what_the_timeline_already_has() {
        let mut f = File::new();
        f.write(&format!("{}\n{}\n", say("old", 1000), say("new", 2000)));
        assert_eq!(texts(&Tail::default().new_prose(&f.path(), 1500.0)), ["new"]);
    }

    #[test]
    fn first_read_of_a_long_transcript_starts_near_its_end() {
        let mut f = File::new();
        let filler = say(&"x".repeat(500), 1000);
        f.write(&(vec![filler; 20].join("\n") + "\n"));
        f.write(&(say("latest", 1001) + "\n"));
        let got = Tail::new(1200).new_prose(&f.path(), 0.0);
        assert_eq!(got.last().map(|e| e.text.as_str()), Some("latest"));
        assert!(got.len() < 5);
    }

    #[test]
    fn subagent_prose_is_not_the_panes_and_the_sentinel_is_stripped() {
        let mut f = File::new();
        f.write(&(claude(json!([{"type": "text", "text": "subagent chatter"}]), 1000, true) + "\n"));
        f.write(&(say("Done.\n\n::seahelm-suggest:: push | open PR", 1001) + "\n"));
        assert_eq!(texts(&Tail::default().new_prose(&f.path(), 0.0)), ["Done."]);
    }

    #[test]
    fn the_model_is_the_latest_one_named_and_outlives_reads_that_name_none() {
        let mut f = File::new();
        let line = |model: &str, sidechain: bool| json!({"type": "assistant", "isSidechain": sidechain, "timestamp": stamp(1000),
            "message": {"role": "assistant", "model": model, "content": [{"type": "text", "text": "hi"}]}}).to_string();
        f.write(&(line("claude-sonnet-5-5", false) + "\n" + &line("claude-opus-5-5", false) + "\n"));
        f.write(&(line("claude-haiku-5-5", true) + "\n" + &line("<synthetic>", false) + "\n"));
        let mut tail = Tail::default();
        tail.new_prose(&f.path(), 0.0);
        assert_eq!(tail.model(&f.path()), Some(&Model { name: "claude-opus-5-5".into(), effort: None }));
        f.write(&(json!({"type": "user", "message": {"role": "user", "content": "go on"}}).to_string() + "\n"));
        tail.new_prose(&f.path(), 0.0);
        assert_eq!(tail.model(&f.path()).map(|m| m.name.as_str()), Some("claude-opus-5-5"));
    }

    fn sys(subtype: &str, content: &str, at: i64) -> String {
        json!({"type": "system", "subtype": subtype, "content": content, "isMeta": false, "timestamp": stamp(at)}).to_string()
    }

    fn cmd(name: &str, args: &str) -> String {
        format!("<command-name>/{name}</command-name>\n            <command-message>{name}</command-message>\n            <command-args>{args}</command-args>")
    }

    fn runs(e: &[Entry]) -> Vec<(String, String, bool, bool)> {
        e.iter().filter_map(|e| e.command.as_ref().map(|c| (e.text.clone(), c.output.clone(), c.markdown, c.error))).collect()
    }

    #[test]
    fn a_local_command_is_read_with_its_output_and_markdown_report() {
        let mut f = File::new();
        let caveat = json!({"type": "user", "isMeta": true, "timestamp": stamp(999), "message": {"role": "user",
            "content": "<local-command-caveat>The command below was run directly in Claude Code</local-command-caveat>"}}).to_string();
        let report = json!({"type": "user", "isMeta": true, "timestamp": stamp(1001), "message": {"role": "user",
            "content": "## Context Usage\n\n**Tokens:** 27.8k / 1m (3%)"}}).to_string();
        f.write(&[caveat, sys("local_command", &cmd("context", ""), 1000),
            sys("local_command", "<local-command-stdout> \u{1b}[1mContext Usage\u{1b}[22m\n\u{1b}[38;2;1;2;3m⛀ ⛁\u{1b}[39m</local-command-stdout>", 1001),
            report, say("after", 1002)].join("\n"));
        f.write("\n");
        let got = Tail::default().new_prose(&f.path(), 0.0);
        assert_eq!(runs(&got), [("/context".to_string(), "## Context Usage\n\n**Tokens:** 27.8k / 1m (3%)".to_string(), true, false)]);
        assert_eq!(texts(&got).last(), Some(&"after"), "prose still read, the caveat and report are not prose");
    }

    #[test]
    fn a_pickers_output_waits_for_it_to_close_and_old_style_user_lines_count() {
        let mut f = File::new();
        let user = |content: &str, at: i64| json!({"type": "user", "timestamp": stamp(at), "message": {"role": "user", "content": content}}).to_string();
        f.write(&(user(&cmd("model", ""), 1000) + "\n"));
        let mut tail = Tail::default();
        assert!(runs(&tail.new_prose(&f.path(), 0.0)).is_empty(), "still open");
        f.write(&(user("<local-command-stdout>Set model to `Opus 5.5`</local-command-stdout>", 1010) + "\n"));
        assert_eq!(runs(&tail.new_prose(&f.path(), 0.0)), [("/model".to_string(), "Set model to `Opus 5.5`".to_string(), false, false)]);
    }

    #[test]
    fn a_prompt_command_is_no_run_and_an_unknown_one_says_so() {
        let mut f = File::new();
        let lines = [
            sys("local_command", &cmd("ship", "main"), 1000),
            say("Shipping main.", 1001),
            sys("informational", "Unknown command: /todos", 1002),
            sys("local_command", &cmd("clear", ""), 1003),
            sys("local_command", "<local-command-stdout></local-command-stdout>", 1003),
        ];
        f.write(&(lines.join("\n") + "\n"));
        let got = Tail::default().new_prose(&f.path(), 0.0);
        assert_eq!(runs(&got), [
            ("/todos".to_string(), "Unknown command".to_string(), false, true),
            ("/clear".to_string(), String::new(), false, false),
        ]);
        assert_eq!(texts(&got)[0], "Shipping main.");
    }

    #[test]
    fn codex_names_its_model_and_effort_in_the_turn_context() {
        let mut f = File::new();
        f.write(&(json!({"type": "turn_context", "timestamp": stamp(1000), "payload": {"model": "gpt-6.1-sol", "effort": "xhigh", "cwd": "/p"}}).to_string() + "\n"));
        let mut tail = Tail::default();
        tail.new_prose(&f.path(), 0.0);
        assert_eq!(tail.model(&f.path()), Some(&Model { name: "gpt-6.1-sol".into(), effort: Some("xhigh".into()) }));
    }

    #[test]
    fn reads_codex_messages_and_reasoning() {
        let mut f = File::new();
        let lines = [
            json!({"type": "response_item", "timestamp": stamp(1000), "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "Checking the merge"}]}}).to_string(),
            json!({"type": "response_item", "timestamp": stamp(1001), "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "已合并 PR"}]}}).to_string(),
            json!({"type": "response_item", "timestamp": stamp(1002), "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "merge it"}]}}).to_string(),
        ];
        f.write(&(lines.join("\n") + "\n"));
        let got = Tail::default().new_prose(&f.path(), 0.0);
        assert_eq!(texts(&got), ["Checking the merge", "已合并 PR"]);
        assert_eq!(got.iter().map(|e| e.thinking).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn reads_cursor_assistant_text_but_not_reasoning_or_tool_calls() {
        let assistant = cursor_message(include_str!("../tests/fixtures/cursor-assistant-message.json"));
        assert_eq!(cursor_message_prose(&assistant).unwrap().text, "I'll inspect the timeline.");
        assert!(cursor_message_prose(&cursor_message(include_str!("../tests/fixtures/cursor-tool-message.json"))).is_none());
    }

    #[test]
    fn cursor_tail_reads_new_assistant_messages_in_store_order() {
        let user = cursor_message(include_str!("../tests/fixtures/cursor-user-message.json"));
        let first = cursor_message(include_str!("../tests/fixtures/cursor-assistant-message.json"));
        let tool = cursor_message(include_str!("../tests/fixtures/cursor-tool-message.json"));
        let second = CursorMessage {
            id: "msg-assistant-2".into(),
            role: "assistant".into(),
            content: json!([{"type": "text", "text": "Now I can explain the fix."}]),
        };
        let rows = [user.clone(), first.clone(), tool.clone(), second.clone()];
        let mut tail = CursorTail::default();
        assert_eq!(texts(&tail.advance("chat", &rows[..3], false)), ["I'll inspect the timeline."]);
        assert_eq!(texts(&tail.advance("chat", &rows, false)), ["Now I can explain the fix."]);
        assert!(tail.advance("chat", &rows, false).is_empty());
    }

    #[test]
    fn cursor_session_start_baselines_existing_history() {
        let user = cursor_message(include_str!("../tests/fixtures/cursor-user-message.json"));
        let first = cursor_message(include_str!("../tests/fixtures/cursor-assistant-message.json"));
        let rows = [user, first];
        let mut tail = CursorTail::default();
        assert!(tail.advance("chat", &rows, true).is_empty());
        let next = CursorMessage {
            id: "msg-assistant-next".into(),
            role: "assistant".into(),
            content: json!([{"type": "text", "text": "A new turn."}]),
        };
        assert_eq!(texts(&tail.advance("chat", &[rows[0].clone(), rows[1].clone(), next], false)), ["A new turn."]);
    }

    #[test]
    fn a_replaced_shorter_file_is_read_from_its_start() {
        let mut f = File::new();
        let mut tail = Tail::default();
        f.write(&(vec![say("a long first session", 1000); 5].join("\n") + "\n"));
        tail.new_prose(&f.path(), 0.0);
        std::fs::write(f.path(), say("fresh", 3000) + "\n").unwrap();
        assert_eq!(texts(&tail.new_prose(&f.path(), 2000.0)), ["fresh"]);
    }

    #[test]
    fn visible_thinking_is_kept_apart_from_what_is_said() {
        let mut f = File::new();
        let lines = [
            claude(json!([{"type": "thinking", "thinking": "", "signature": "redacted"}]), 1000, false),
            claude(json!([{"type": "thinking", "thinking": "链路验证通了，接下来查时间戳格式。\n\n"}]), 1001, false),
            say("顺序对了。", 1002),
        ];
        f.write(&(lines.join("\n") + "\n"));
        let got = Tail::default().new_prose(&f.path(), 0.0);
        assert_eq!(got.iter().map(|e| e.thinking).collect::<Vec<_>>(), [true, false]);
        assert_eq!(texts(&got), ["链路验证通了，接下来查时间戳格式。", "顺序对了。"]);
    }

    #[test]
    fn reads_antigravity_planner_response_prose_and_model() {
        let mut f = File::new();
        let line = json!({
            "type": "PLANNER_RESPONSE",
            "created_at": stamp(1005),
            "model": "gemini-4-neon-high",
            "thinking": "checking",
            "content": "Done.\n\n::seahelm-suggest:: ship | test\n"
        })
        .to_string();
        f.write(&(line + "\n"));
        let mut tail = Tail::default();
        let got = tail.new_prose(&f.path(), 0.0);
        assert_eq!(texts(&got), ["Done."]);
        assert_eq!(tail.model(&f.path()), Some(&Model { name: "gemini-4-neon-high".into(), effort: None }));
    }

    #[test]
    fn iso8601() {
        assert_eq!(parse_iso8601("2026-11-03T09:30:00Z"), Some(1_793_698_200.0));
        assert_eq!(parse_iso8601("2026-11-03T17:30:00.500+08:00"), Some(1_793_698_200.5));
        assert_eq!(parse_iso8601("nope"), None);
    }
}
