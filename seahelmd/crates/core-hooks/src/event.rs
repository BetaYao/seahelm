//! What a hook payload says: which agent, which session, which lifecycle
//! event, where.
//!
//! Three payload shapes reach the `hook` method, and `parse` tells them
//! apart:
//!
//! - **Generic** (`event`, `source`, `session_id`, `cwd`, `data`): what the
//!   OpenCode and Pi plugins and `seahelm-suggest` send.
//! - **Native Claude/Codex** (`hook_event_name` in PascalCase, every other
//!   field flat beside it): what the `seahelm-hook` shim forwards verbatim.
//! - **Cursor** (`hook_event_name` in camelCase, `conversation_id`,
//!   `workspace_roots`): shaped nothing like Claude's, so it has its own
//!   adapter rather than failing Claude's required fields.
//!
//! The shim splices in `seahelm_source` (who invoked it) and
//! `seahelm_pane_id`; the declared source always beats key sniffing.

use seahelm_core_types::AgentStatus;
use serde_json::Value;

use crate::Map;

/// Every lifecycle event seahelm understands, by its wire name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WebhookEventType {
    SessionStart,
    ToolUseStart,
    ToolUseEnd,
    AgentStop,
    Notification,
    Error,
    Prompt,
    WorktreeCreate,
    UserPrompt,
    ToolUseFailed,
    StopFailure,
    SubagentStart,
    SubagentStop,
    CwdChanged,
    Suggest,
    /// Cursor `afterAgentResponse`: the turn's final assistant prose (in
    /// `text`). Not a status signal; it is where Cursor's inline
    /// `::seahelm-suggest::` line is harvested from.
    AssistantResponse,
    /// Mid-turn running heartbeat (e.g. Antigravity `PreInvocation` after the
    /// turn's first invocation). Refreshes running activity without starting a
    /// new user prompt or tool entry.
    Activity,
}

impl WebhookEventType {
    pub const ALL: [WebhookEventType; 17] = [
        Self::SessionStart,
        Self::ToolUseStart,
        Self::ToolUseEnd,
        Self::AgentStop,
        Self::Notification,
        Self::Error,
        Self::Prompt,
        Self::WorktreeCreate,
        Self::UserPrompt,
        Self::ToolUseFailed,
        Self::StopFailure,
        Self::SubagentStart,
        Self::SubagentStop,
        Self::CwdChanged,
        Self::Suggest,
        Self::AssistantResponse,
        Self::Activity,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::ToolUseStart => "tool_use_start",
            Self::ToolUseEnd => "tool_use_end",
            Self::AgentStop => "agent_stop",
            Self::Notification => "notification",
            Self::Error => "error",
            Self::Prompt => "prompt",
            Self::WorktreeCreate => "worktree_create",
            Self::UserPrompt => "user_prompt",
            Self::ToolUseFailed => "tool_use_failed",
            Self::StopFailure => "stop_failure",
            Self::SubagentStart => "subagent_start",
            Self::SubagentStop => "subagent_stop",
            Self::CwdChanged => "cwd_changed",
            Self::Suggest => "suggest",
            Self::AssistantResponse => "assistant_response",
            Self::Activity => "activity",
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// The status this event implies on its own. A subagent finishing does
    /// not make the main agent idle — it usually resumes — so it reads as
    /// running.
    pub fn agent_status(&self, data: &Map) -> AgentStatus {
        match self {
            Self::SessionStart
            | Self::ToolUseStart
            | Self::ToolUseEnd
            | Self::SubagentStart
            | Self::SubagentStop
            | Self::UserPrompt
            | Self::ToolUseFailed
            | Self::WorktreeCreate
            | Self::CwdChanged
            | Self::Activity => AgentStatus::Running,
            Self::AgentStop => AgentStatus::Idle,
            Self::Error | Self::StopFailure => AgentStatus::Error,
            Self::Prompt => AgentStatus::Waiting,
            Self::Suggest | Self::AssistantResponse => AgentStatus::Unknown,
            Self::Notification => match data.get("level").and_then(Value::as_str) {
                Some("error") => AgentStatus::Error,
                Some("warning") => AgentStatus::Waiting,
                _ => AgentStatus::Unknown,
            },
        }
    }

    /// Claude Code's (and Codex's) `hook_event_name`.
    pub fn from_claude_code(name: &str) -> Option<Self> {
        Some(match name {
            "SessionStart" => Self::SessionStart,
            "PreToolUse" => Self::ToolUseStart,
            "PostToolUse" => Self::ToolUseEnd,
            "Stop" => Self::AgentStop,
            "SubagentStop" => Self::SubagentStop,
            "Notification" => Self::Notification,
            "WorktreeCreate" => Self::WorktreeCreate,
            "UserPromptSubmit" => Self::UserPrompt,
            "PostToolUseFailure" => Self::ToolUseFailed,
            "StopFailure" => Self::StopFailure,
            "SubagentStart" => Self::SubagentStart,
            "CwdChanged" => Self::CwdChanged,
            _ => return None,
        })
    }

    /// Cursor's camelCase `hook_event_name`. Disjoint from Claude's
    /// PascalCase set, so a name match alone is unambiguous.
    pub fn from_cursor(name: &str) -> Option<Self> {
        Some(match name {
            "sessionStart" => Self::SessionStart,
            "beforeSubmitPrompt" => Self::UserPrompt,
            "preToolUse" | "beforeShellExecution" | "beforeMCPExecution" | "beforeReadFile" => {
                Self::ToolUseStart
            }
            "postToolUse" => Self::ToolUseEnd,
            "afterAgentResponse" => Self::AssistantResponse,
            "postToolUseFailure" => Self::ToolUseFailed,
            "stop" => Self::AgentStop,
            _ => return None,
        })
    }
}

/// One hook event, whichever shape it arrived in.
#[derive(Clone, Debug, PartialEq)]
pub struct WebhookEvent {
    /// "claude-code", "codex", "cursor", "opencode", "pi", "seahelm-suggest", …
    pub source: String,
    pub session_id: String,
    pub event: WebhookEventType,
    pub cwd: String,
    /// Everything the payload carried that is not routing metadata. Empty
    /// where the Swift had `nil`.
    pub data: Map,
    /// The agent's own session/transcript file, when the payload names one
    /// (Claude's `transcript_path`, a generic payload's `session_path`): the
    /// resume handle for agents that resume by path.
    pub session_path: Option<String>,
    /// `seahelm_pane_id`, spliced in by the shim: a seahelmd session name or
    /// a client's pane alias. None for hooks from outside a pane.
    pub pane_id: Option<String>,
}

impl WebhookEvent {
    /// An event with no session path or pane, for building synthetic events
    /// and tests.
    pub fn new(source: &str, session_id: &str, event: WebhookEventType, cwd: &str, data: Map) -> Self {
        WebhookEvent {
            source: source.to_string(),
            session_id: session_id.to_string(),
            event,
            cwd: cwd.to_string(),
            data,
            session_path: None,
            pane_id: None,
        }
    }

    pub fn data_str(&self, key: &str) -> Option<&str> {
        self.data.get(key).and_then(Value::as_str)
    }

    /// Whether this event comes from a subagent: its `agent_id` marks a
    /// nested context, which must never speak for the pane.
    pub fn is_subagent(&self) -> bool {
        self.data.contains_key("agent_id")
    }
}

/// Why a payload was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    NotAnObject,
    MissingRequiredField,
    UnknownEventType(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::NotAnObject => write!(f, "hook payload is not a JSON object"),
            ParseError::MissingRequiredField => write!(f, "hook payload lacks a required field"),
            ParseError::UnknownEventType(t) => write!(f, "unknown hook event type {t:?}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// A hook payload as a `WebhookEvent`, or None when it is not one.
pub fn parse(payload: &Value) -> Option<WebhookEvent> {
    try_parse(payload).ok()
}

/// `parse`, saying why when it refuses.
pub fn try_parse(payload: &Value) -> Result<WebhookEvent, ParseError> {
    let json = payload.as_object().ok_or(ParseError::NotAnObject)?;
    // Antigravity names the event only as camelCase `hookEventName`. Grok
    // sends that key too, but also Claude's `hook_event_name`, so both keys
    // together is a native payload, not Antigravity.
    if let Some(name) = str_field(json, "hookEventName") {
        if !json.contains_key("hook_event_name") {
            return parse_antigravity(json, name);
        }
    }
    match json.get("hook_event_name").and_then(Value::as_str) {
        Some(name) if is_cursor_hook(json, name) => parse_cursor(json, name),
        Some(name) => parse_native(json, name),
        None => parse_generic(json),
    }
}

/// `parse` on raw bytes; invalid JSON is a refusal like any other.
pub fn parse_bytes(bytes: &[u8]) -> Result<WebhookEvent, ParseError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ParseError::NotAnObject)?;
    try_parse(&value)
}

fn str_field<'a>(json: &'a Map, key: &str) -> Option<&'a str> {
    json.get(key).and_then(Value::as_str)
}

fn owned(json: &Map, key: &str) -> Option<String> {
    str_field(json, key).map(str::to_string)
}

fn parse_generic(json: &Map) -> Result<WebhookEvent, ParseError> {
    let (Some(source), Some(session_id), Some(raw), Some(cwd)) =
        (str_field(json, "source"), str_field(json, "session_id"), str_field(json, "event"), str_field(json, "cwd"))
    else {
        return Err(ParseError::MissingRequiredField);
    };
    let event = WebhookEventType::from_wire(raw).ok_or_else(|| ParseError::UnknownEventType(raw.into()))?;
    Ok(WebhookEvent {
        source: source.into(),
        session_id: session_id.into(),
        event,
        cwd: cwd.into(),
        data: json.get("data").and_then(Value::as_object).cloned().unwrap_or_default(),
        session_path: owned(json, "session_path"),
        pane_id: owned(json, "seahelm_pane_id"),
    })
}

fn parse_native(json: &Map, name: &str) -> Result<WebhookEvent, ParseError> {
    let session_id = str_field(json, "session_id").or_else(|| str_field(json, "sessionId"));
    let cwd = str_field(json, "cwd");
    let (Some(session_id), Some(cwd)) = (session_id, cwd) else {
        return Err(ParseError::MissingRequiredField);
    };
    let event = WebhookEventType::from_claude_code(name).ok_or_else(|| ParseError::UnknownEventType(name.into()))?;
    // The shim declares who invoked it; guessing is only for hook configs
    // written by an older seahelm that passed no source argument.
    let source = owned(json, "seahelm_source").unwrap_or_else(|| infer_native_source(json, name).into());
    const RESERVED: [&str; 7] =
        ["hook_event_name", "session_id", "cwd", "transcript_path", "permission_mode", "seahelm_pane_id", "seahelm_source"];
    let mut data: Map = json.iter().filter(|(k, _)| !RESERVED.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    // Grok's envelope is camelCase, with snake_case aliases. If a payload
    // arrived with only the camelCase keys, copy them to the names decode reads.
    if !data.contains_key("tool_name") {
        if let Some(name) = str_field(json, "toolName") {
            data.insert("tool_name".into(), name.into());
        }
    }
    if !data.contains_key("tool_input") {
        if let Some(input) = json.get("toolInput") {
            data.insert("tool_input".into(), input.clone());
        }
    }
    if !data.contains_key("prompt") {
        if let Some(prompt) = str_field(json, "prompt") {
            data.insert("prompt".into(), prompt.into());
        }
    }
    if !data.contains_key("last_assistant_message") {
        if let Some(msg) = str_field(json, "lastAssistantMessage") {
            data.insert("last_assistant_message".into(), msg.into());
        }
    }
    Ok(WebhookEvent {
        source,
        session_id: session_id.into(),
        event,
        cwd: cwd.into(),
        data,
        // Claude Code's `transcript_path` is the session's on-disk file.
        session_path: owned(json, "transcript_path")
            .or_else(|| owned(json, "transcriptPath"))
            .or_else(|| owned(json, "session_path")),
        pane_id: owned(json, "seahelm_pane_id"),
    })
}

fn is_cursor_hook(json: &Map, name: &str) -> bool {
    if str_field(json, "seahelm_source") == Some("cursor") || json.contains_key("cursor_version") {
        return true;
    }
    WebhookEventType::from_cursor(name).is_some() && !json.contains_key("session_id")
}

fn parse_cursor(json: &Map, name: &str) -> Result<WebhookEvent, ParseError> {
    let event = WebhookEventType::from_cursor(name).ok_or_else(|| ParseError::UnknownEventType(name.into()))?;
    // The conversation id is also the chat directory under
    // `~/.cursor/chats/<md5(cwd)>/`, so it doubles as the title lookup key.
    let session_id = str_field(json, "conversation_id")
        .or_else(|| str_field(json, "session_id"))
        .filter(|s| !s.is_empty())
        .ok_or(ParseError::MissingRequiredField)?;
    let cwd = cursor_cwd(json).ok_or(ParseError::MissingRequiredField)?;
    const RESERVED: [&str; 7] =
        ["hook_event_name", "conversation_id", "session_id", "workspace_roots", "cwd", "seahelm_pane_id", "seahelm_source"];
    let mut data: Map =
        json.iter().filter(|(k, _)| !RESERVED.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    // Cursor counts stop-hook re-entries itself; expose that under the name
    // the rest of seahelm already understands from Claude.
    if event == WebhookEventType::AgentStop {
        if let Some(loops) = json.get("loop_count").and_then(Value::as_i64) {
            data.insert("stop_hook_active".into(), Value::Bool(loops > 0));
        }
    }
    Ok(WebhookEvent {
        source: "cursor".into(),
        session_id: session_id.into(),
        event,
        cwd,
        data,
        session_path: owned(json, "session_path"),
        pane_id: owned(json, "seahelm_pane_id"),
    })
}

fn cursor_cwd(json: &Map) -> Option<String> {
    if let Some(roots) = json.get("workspace_roots").and_then(Value::as_array) {
        // Swift read the roots as `[String]`: one non-string spoils the list.
        if roots.iter().all(Value::is_string) {
            if let Some(first) = roots.first().and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return Some(first.into());
            }
        }
    }
    str_field(json, "cwd").filter(|s| !s.is_empty()).map(str::to_string)
}

/// Antigravity CLI's payload (`agy`, `~/.gemini/config/hooks.json`): every
/// key camelCase, the session a `conversationId`, the tool call a
/// `toolCall {name, args}`. Read into the names the rest of seahelm knows
/// from Claude Code: `prompt`, `tool_name` / `tool_input` (its shell tool
/// `run_command` as `Bash` with a `command`, its file writes as `Write` /
/// `Edit` with a `file_path`), `model`, `stop_hook_active`.
///
/// A turn is one or more invocations of the model: the first one's
/// `PreInvocation` is the user's prompt; later ones (after a tool call)
/// keep the pane's running heartbeat alive without starting a new prompt.
fn parse_antigravity(json: &Map, name: &str) -> Result<WebhookEvent, ParseError> {
    let event = match name {
        "SessionStart" => WebhookEventType::SessionStart,
        "PreInvocation" if json.get("invocationNum").and_then(Value::as_i64).unwrap_or(0) == 0 => {
            WebhookEventType::UserPrompt
        }
        "PreInvocation" => WebhookEventType::Activity,
        "PreToolUse" => WebhookEventType::ToolUseStart,
        "PostToolUse" if str_field(json, "error").is_some_and(|e| !e.is_empty()) => WebhookEventType::ToolUseFailed,
        "PostToolUse" => WebhookEventType::ToolUseEnd,
        // When `fullyIdle` is explicitly `false`, background tasks or
        // subagents are still running and will wake the parent turn up, so
        // keep the pane Running while still tailing its intermediate reply.
        "Stop" if json.get("fullyIdle").and_then(Value::as_bool) == Some(false) => WebhookEventType::Activity,
        "Stop" => WebhookEventType::AgentStop,
        other => return Err(ParseError::UnknownEventType(other.into())),
    };
    let session_id = str_field(json, "conversationId").filter(|s| !s.is_empty()).ok_or(ParseError::MissingRequiredField)?;
    let cwd = str_field(json, "cwd")
        .filter(|s| !s.is_empty())
        .or_else(|| json.get("workspacePaths").and_then(Value::as_array)?.first()?.as_str())
        .ok_or(ParseError::MissingRequiredField)?;
    const RESERVED: [&str; 7] =
        ["hookEventName", "conversationId", "cwd", "transcriptPath", "toolCall", "seahelm_pane_id", "seahelm_source"];
    let mut data: Map =
        json.iter().filter(|(k, _)| !RESERVED.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    if event == WebhookEventType::UserPrompt {
        if let Some(prompt) = str_field(json, "lastUserInput") {
            data.insert("prompt".into(), prompt.into());
        }
    }
    if let Some(model) = str_field(json, "modelName").filter(|m| !m.is_empty()) {
        data.insert("model".into(), model.into());
    }
    if let Some(call) = json.get("toolCall").and_then(Value::as_object) {
        let (tool, input) = antigravity_tool(call);
        data.insert("tool_name".into(), tool.into());
        data.insert("tool_input".into(), Value::Object(input));
    }
    if event == WebhookEventType::AgentStop {
        let continuing = json.get("continuationActive").and_then(Value::as_bool).unwrap_or(false);
        data.insert("stop_hook_active".into(), Value::Bool(continuing));
    }
    Ok(WebhookEvent {
        source: "antigravity".into(),
        session_id: session_id.into(),
        event,
        cwd: cwd.into(),
        data,
        session_path: owned(json, "transcriptPath"),
        pane_id: owned(json, "seahelm_pane_id"),
    })
}

/// Whether an Antigravity transcript belongs to a subagent rather than a
/// user-facing conversation. Subagent conversations start at step 0 with a
/// `SYSTEM_MESSAGE` (`source: "SYSTEM_SDK"`) and never have a `USER_INPUT` at
/// step 0; main conversations always start with `USER_INPUT`.
pub fn antigravity_transcript_is_subagent(path: &str) -> bool {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut reader = std::io::BufReader::new(file);
    let mut line = String::new();
    while line.trim().is_empty() {
        line.clear();
        if reader.read_line(&mut line).ok().unwrap_or(0) == 0 {
            return false;
        }
    }
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return false };
    v.get("type").and_then(Value::as_str) == Some("SYSTEM_MESSAGE")
        && v.get("step_index").and_then(Value::as_u64).unwrap_or(0) == 0
}

/// Whether `conversation_id` is recorded as a spawned subagent under the
/// parent conversation whose transcript lives at `parent_transcript`.
/// Antigravity writes `<parent>/.system_generated/subagents/<id>.json` when
/// `invoke_subagent` spawns the child, before the child's first hook fires.
pub fn antigravity_is_child_of(parent_transcript: &str, conversation_id: &str) -> bool {
    if conversation_id.is_empty()
        || conversation_id.contains(['/', '\\'])
        || conversation_id == "."
        || conversation_id == ".."
    {
        return false;
    }
    let file = format!("{conversation_id}.json");
    let mut dir = std::path::Path::new(parent_transcript).parent();
    for _ in 0..3 {
        let Some(d) = dir else { break };
        if d.join("subagents").join(&file).is_file()
            || d.join(".system_generated").join("subagents").join(&file).is_file()
        {
            return true;
        }
        dir = d.parent();
    }
    false
}

/// Unwrap Antigravity's `<USER_REQUEST>\n...\n</USER_REQUEST>` envelope from
/// a transcript `USER_INPUT` step's `content` so it compares cleanly against
/// `PreInvocation`'s `lastUserInput`.
fn unwrap_antigravity_user_request(content: &str) -> &str {
    if let Some((_, after)) = content.split_once("<USER_REQUEST>") {
        if let Some((inner, _)) = after.split_once("</USER_REQUEST>") {
            return inner.trim();
        }
    }
    content.trim()
}

/// Whether an Antigravity turn's newest trigger in `transcriptPath` is a
/// system wakeup (`SYSTEM_MESSAGE`, e.g. a `schedule` timer, background task
/// completion, or subagent `send_message`) rather than a new `USER_INPUT`.
///
/// Antigravity fires `PreInvocation` (`invocationNum: 0`) for both and keeps
/// the previous `lastUserInput` on system wakeups — often before flushing the
/// new `SYSTEM_MESSAGE` step to `transcript.jsonl`. Scanning backwards:
/// - A `USER_INPUT` with no `PLANNER_RESPONSE` after it is a real user turn.
/// - A `SYSTEM_MESSAGE` after the latest `PLANNER_RESPONSE` is a system wakeup.
/// - If the file still ends at a `PLANNER_RESPONSE` (the wakeup step has not
///   flushed yet) and `prompt` matches the already-answered `USER_INPUT`
///   before it, this is also a system wakeup rather than a new user prompt.
pub fn antigravity_is_system_turn(path: &str, prompt: Option<&str>) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let mut saw_system = false;
    let mut saw_planner = false;
    let prompt = prompt.map(str::trim).filter(|p| !p.is_empty());
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return false };
        match v.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") => {
                if !saw_planner {
                    return false;
                }
                let Some(prompt) = prompt else { return false };
                let Some(content) = v.get("content").and_then(Value::as_str) else { return false };
                let recorded = unwrap_antigravity_user_request(content);
                if recorded == prompt {
                    return true;
                }
                let truncated = v
                    .get("truncated_fields")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());
                if truncated {
                    let prefix = recorded.strip_suffix("...").unwrap_or(recorded).trim_end();
                    if !prefix.is_empty() && prompt.starts_with(prefix) {
                        return true;
                    }
                }
                return false;
            }
            Some("SYSTEM_MESSAGE") if !saw_planner => saw_system = true,
            Some("PLANNER_RESPONSE") => {
                if saw_system {
                    return true;
                }
                saw_planner = true;
            }
            _ => {}
        }
    }
    saw_system
}

/// The turn's final reply, read from an Antigravity transcript. Stop carries
/// no `last_assistant_message`; the reply is the newest `PLANNER_RESPONSE`
/// with no tool calls. `transcript.jsonl` may truncate long fields, so the
/// sibling `transcript_full.jsonl` is preferred when it is there.
pub fn antigravity_last_reply(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    let full = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| *n == "transcript.jsonl")
        .map(|_| path.with_file_name("transcript_full.jsonl"))
        .filter(|p| p.is_file());
    let text = std::fs::read_to_string(full.as_deref().unwrap_or(path)).ok()?;
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        match v.get("type").and_then(Value::as_str) {
            Some("SYSTEM_MESSAGE") => continue,
            Some("PLANNER_RESPONSE") => {
                let calls = v.get("tool_calls").and_then(Value::as_array);
                if calls.is_some_and(|c| !c.is_empty()) {
                    return None;
                }
                let content = v.get("content").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
                return Some(content.to_string());
            }
            _ => return None,
        }
    }
    None
}

/// An Antigravity tool call as Claude Code would name it, its own
/// arguments kept beside the keys added.
fn antigravity_tool(call: &Map) -> (String, Map) {
    let name = str_field(call, "name").unwrap_or("").to_string();
    let mut input = call.get("args").and_then(Value::as_object).cloned().unwrap_or_default();
    let arg = |input: &Map, keys: &[&str]| keys.iter().find_map(|k| str_field(input, k).map(str::to_string));
    let renamed = match name.as_str() {
        "run_command" => arg(&input, &["CommandLine", "command"]).map(|c| ("Bash", "command", c)),
        "write_to_file" | "write_file" => arg(&input, &["TargetFile", "file_path", "path"]).map(|p| ("Write", "file_path", p)),
        "replace_file_content" | "multi_replace_file_content" | "edit_file" => {
            arg(&input, &["TargetFile", "file_path", "path"]).map(|p| ("Edit", "file_path", p))
        }
        _ => None,
    };
    match renamed {
        Some((tool, key, value)) => {
            input.insert(key.into(), value.into());
            (tool.into(), input)
        }
        None => (name, input),
    }
}

/// The legacy guess for payloads with no `seahelm_source`. Key sniffing is
/// fragile and must stay conservative: `duration_ms`, `model`, `agent_id`
/// and `agent_type` were dropped from the Codex set because Claude Code
/// sends them too, which typed every Claude tool hook as Codex.
fn infer_native_source(json: &Map, name: &str) -> &'static str {
    if matches!(
        name,
        "Notification" | "WorktreeCreate" | "PostToolUseFailure" | "StopFailure" | "SubagentStart" | "SubagentStop" | "CwdChanged"
    ) {
        return "claude-code";
    }
    const CODEX_KEYS: [&str; 4] = ["turn_id", "call_id", "tool_kind", "output_preview"];
    if CODEX_KEYS.iter().any(|k| json.contains_key(*k)) {
        "codex"
    } else {
        "claude-code"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_ref::{AgentSessionRef, Kind};
    use seahelm_core_types::AgentType;
    use serde_json::json;

    fn p(s: &str) -> Result<WebhookEvent, ParseError> {
        parse_bytes(s.as_bytes())
    }

    fn m(v: Value) -> Map {
        v.as_object().unwrap().clone()
    }

    // MARK: - Generic protocol parsing

    #[test]
    fn test_parse_generic_event() {
        let e = p(r#"{"source":"claude-code","session_id":"sess_1","event":"tool_use_start","cwd":"/tmp/project","timestamp":"2026-03-20T12:00:00Z","data":{"tool":"Bash"}}"#).unwrap();
        assert_eq!(e.source, "claude-code");
        assert_eq!(e.session_id, "sess_1");
        assert_eq!(e.event, WebhookEventType::ToolUseStart);
        assert_eq!(e.cwd, "/tmp/project");
    }

    #[test]
    fn test_parses_seahelm_pane_id() {
        let generic = r#"{"seahelm_pane_id":"seahelm-repo-main","source":"claude-code","session_id":"s","event":"worktree_create","cwd":"/p","data":{}}"#;
        assert_eq!(p(generic).unwrap().pane_id.as_deref(), Some("seahelm-repo-main"));
        let native = r#"{"seahelm_pane_id":"seahelm-repo-main","hook_event_name":"PreToolUse","session_id":"s","cwd":"/p"}"#;
        let ev = p(native).unwrap();
        assert_eq!(ev.pane_id.as_deref(), Some("seahelm-repo-main"));
        assert!(ev.data.get("seahelm_pane_id").is_none());
    }

    #[test]
    fn test_parse_generic_event_all_types() {
        for (raw, expected) in [
            ("session_start", WebhookEventType::SessionStart),
            ("tool_use_start", WebhookEventType::ToolUseStart),
            ("tool_use_end", WebhookEventType::ToolUseEnd),
            ("agent_stop", WebhookEventType::AgentStop),
            ("notification", WebhookEventType::Notification),
            ("error", WebhookEventType::Error),
            ("prompt", WebhookEventType::Prompt),
        ] {
            let e = p(&format!(r#"{{"source":"test","session_id":"s","event":"{raw}","cwd":"/tmp"}}"#)).unwrap();
            assert_eq!(e.event, expected, "Failed for {raw}");
        }
    }

    #[test]
    fn test_parse_missing_required_field_throws() {
        assert!(p(r#"{"source":"test","event":"agent_stop","cwd":"/tmp"}"#).is_err());
    }

    // MARK: - Claude Code native payload adapter

    #[test]
    fn test_parse_claude_code_pre_tool_use() {
        let e = p(r#"{"hook_event_name":"PreToolUse","session_id":"sess_abc","cwd":"/tmp/project","tool_name":"Bash","tool_input":{"command":"ls"}}"#).unwrap();
        assert_eq!(e.source, "claude-code");
        assert_eq!(e.session_id, "sess_abc");
        assert_eq!(e.event, WebhookEventType::ToolUseStart);
        assert_eq!(e.cwd, "/tmp/project");
    }

    #[test]
    fn test_parse_claude_code_stop() {
        let e = p(r#"{"hook_event_name":"Stop","session_id":"sess_abc","cwd":"/tmp/project","stop_reason":"end_turn"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::AgentStop);
    }

    #[test]
    fn test_parse_claude_code_notification() {
        let e = p(r#"{"hook_event_name":"Notification","session_id":"sess_abc","cwd":"/tmp/project","title":"Done","message":"All tests pass","level":"info"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::Notification);
        assert_eq!(e.data_str("level"), Some("info"));
        assert_eq!(e.data_str("message"), Some("All tests pass"));
    }

    #[test]
    fn test_parse_claude_code_session_start() {
        let e = p(r#"{"hook_event_name":"SessionStart","session_id":"sess_new","cwd":"/tmp/project"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::SessionStart);
        assert_eq!(e.source, "claude-code");
    }

    #[test]
    fn test_parse_claude_code_post_tool_use() {
        let e = p(r#"{"hook_event_name":"PostToolUse","session_id":"sess_abc","cwd":"/tmp/project","tool_name":"Read"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::ToolUseEnd);
    }

    #[test]
    fn test_claude_tool_hook_with_execution_metadata_is_not_codex() {
        let e = p(r#"{"hook_event_name":"PostToolUse","session_id":"sess_abc","cwd":"/tmp/project",
            "tool_name":"Bash","agent_id":"a1","agent_type":"general-purpose","duration_ms":42,
            "model":"claude-opus-5"}"#).unwrap();
        assert_eq!(e.source, "claude-code");
    }

    #[test]
    fn test_explicit_seahelm_source_wins() {
        let codex_shaped = r#"{"seahelm_source":"claude-code","hook_event_name":"PostToolUse","session_id":"s",
            "cwd":"/p","turn_id":"t1","call_id":"c1"}"#;
        assert_eq!(p(codex_shaped).unwrap().source, "claude-code");
        let claude_shaped = r#"{"seahelm_source":"codex","hook_event_name":"SubagentStop","session_id":"s","cwd":"/p"}"#;
        assert_eq!(p(claude_shaped).unwrap().source, "codex");
    }

    #[test]
    fn test_seahelm_source_is_not_leaked_into_data() {
        let e = p(r#"{"seahelm_source":"codex","hook_event_name":"PostToolUse","session_id":"s","cwd":"/p","tool_name":"Bash"}"#).unwrap();
        assert!(e.data.get("seahelm_source").is_none());
        assert_eq!(e.data_str("tool_name"), Some("Bash"));
    }

    #[test]
    fn test_hook_source_maps_to_agent_type() {
        assert_eq!(AgentType::from_hook_source("claude-code"), AgentType::ClaudeCode);
        assert_eq!(AgentType::from_hook_source("codex"), AgentType::Codex);
        assert_eq!(AgentType::from_hook_source("opencode"), AgentType::OpenCode);
        assert_eq!(AgentType::from_hook_source("pi"), AgentType::Pi);
        assert_eq!(AgentType::from_hook_source("cursor"), AgentType::Cursor);
        assert_eq!(AgentType::from_hook_source("grok"), AgentType::Grok);
        assert_eq!(AgentType::from_hook_source("nope"), AgentType::Unknown);
    }

    /// Grok sends both `hookEventName` (snake_case, e.g. `pre_tool_use`) and
    /// Claude's `hook_event_name` (`PreToolUse`). The camelCase key alone is
    /// Antigravity's; with both keys this is a native payload, not Antigravity.
    #[test]
    fn test_parse_grok_native_payload_is_not_antigravity() {
        let e = p(r#"{"seahelm_source":"grok","hookEventName":"pre_tool_use","hook_event_name":"PreToolUse",
            "sessionId":"abc-123","session_id":"abc-123","cwd":"/tmp/project",
            "toolName":"run_terminal_command","tool_name":"run_terminal_command",
            "transcript_path":"/tmp/grok.jsonl"}"#).unwrap();
        assert_eq!(e.source, "grok");
        assert_eq!(e.event, WebhookEventType::ToolUseStart);
        assert_eq!(e.session_id, "abc-123");
        assert_eq!(e.session_path.as_deref(), Some("/tmp/grok.jsonl"));
        assert_eq!(e.data_str("tool_name"), Some("run_terminal_command"));
    }

    #[test]
    fn test_parse_codex_native_session_start() {
        let e = p(r#"{"hook_event_name":"SessionStart","session_id":"sess_codex","cwd":"/tmp/project","model":"gpt-5.4","turn_id":"turn_123"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::SessionStart);
        assert_eq!(e.source, "codex");
        assert_eq!(e.data_str("model"), Some("gpt-5.4"));
    }

    // MARK: - Antigravity CLI payload adapter

    #[test]
    fn test_parse_antigravity_turn() {
        let base = r#""conversationId":"9f1c2d3e-0000-4000-8000-000000000001","workspacePaths":["/w/repo"],"cwd":"/w/repo",
            "transcriptPath":"/h/.gemini/antigravity-cli/brain/9f1c/.system_generated/logs/transcript.jsonl",
            "modelName":"gemini-3-pro","lastUserInput":"fix the build""#;
        let ev = |rest: &str| p(&format!("{{{base},{rest}}}"));
        let start = ev(r#""hookEventName":"SessionStart""#).unwrap();
        assert_eq!(start.source, "antigravity");
        assert_eq!(start.event, WebhookEventType::SessionStart);
        assert_eq!(start.session_id, "9f1c2d3e-0000-4000-8000-000000000001");
        assert_eq!(start.cwd, "/w/repo");
        assert!(start.session_path.as_deref().is_some_and(|p| p.ends_with("transcript.jsonl")));
        assert_eq!(start.data_str("model"), Some("gemini-3-pro"));

        // The turn's first invocation is the prompt; later ones keep the
        // running heartbeat alive without duplicating the prompt.
        let prompt = ev(r#""hookEventName":"PreInvocation","invocationNum":0,"initialNumSteps":3"#).unwrap();
        assert_eq!(prompt.event, WebhookEventType::UserPrompt);
        assert_eq!(prompt.data_str("prompt"), Some("fix the build"));
        let next_step = ev(r#""hookEventName":"PreInvocation","invocationNum":2"#).unwrap();
        assert_eq!(next_step.event, WebhookEventType::Activity);
        assert_eq!(next_step.data_str("prompt"), None);
        assert!(ev(r#""hookEventName":"PostInvocation","invocationNum":0"#).is_err());

        // Its shell tool reads as Bash, its file writes as Write / Edit.
        let tool = ev(r#""hookEventName":"PreToolUse","stepIdx":4,
            "toolCall":{"id":"t1","name":"run_command","args":{"CommandLine":"cd ../wt && make","Cwd":"/w/repo"}}"#).unwrap();
        assert_eq!(tool.event, WebhookEventType::ToolUseStart);
        assert_eq!(tool.data_str("tool_name"), Some("Bash"));
        assert_eq!(tool.data["tool_input"]["command"], "cd ../wt && make");
        assert_eq!(tool.data["tool_input"]["Cwd"], "/w/repo");
        let write = ev(r#""hookEventName":"PostToolUse","error":"",
            "toolCall":{"id":"t2","name":"write_to_file","args":{"TargetFile":"/w/wt/a.rs"}}"#).unwrap();
        assert_eq!(write.event, WebhookEventType::ToolUseEnd);
        assert_eq!(write.data_str("tool_name"), Some("Write"));
        assert_eq!(write.data["tool_input"]["file_path"], "/w/wt/a.rs");
        let failed = ev(r#""hookEventName":"PostToolUse","error":"exit 1","toolCall":{"name":"view_file","args":{}}"#).unwrap();
        assert_eq!(failed.event, WebhookEventType::ToolUseFailed);
        assert_eq!(failed.data_str("tool_name"), Some("view_file"));

        let stop = ev(r#""hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","fullyIdle":true,"continuationActive":false"#).unwrap();
        assert_eq!(stop.event, WebhookEventType::AgentStop);
        assert_eq!(stop.data.get("stop_hook_active"), Some(&Value::Bool(false)));
        let waiting_on_subagents = ev(r#""hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","fullyIdle":false,"continuationActive":false"#).unwrap();
        assert_eq!(waiting_on_subagents.event, WebhookEventType::Activity);
        assert_eq!(AgentType::from_hook_source("antigravity"), AgentType::Antigravity);

        // No conversation, nothing to file it under.
        assert!(p(r#"{"hookEventName":"Stop","cwd":"/w"}"#).is_err());
    }

    #[test]
    fn antigravity_subagent_detection_uses_step_zero_and_parent_subagents_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let parent_logs = tmp.path().join("parent/.system_generated/logs");
        let parent_subs = tmp.path().join("parent/.system_generated/subagents");
        let sub_logs = tmp.path().join("sub-1/.system_generated/logs");
        std::fs::create_dir_all(&parent_logs).unwrap();
        std::fs::create_dir_all(&parent_subs).unwrap();
        std::fs::create_dir_all(&sub_logs).unwrap();
        let parent_t = parent_logs.join("transcript_full.jsonl");
        let sub_t = sub_logs.join("transcript_full.jsonl");
        std::fs::write(&parent_t, "{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"content\":\"hi\"}\n").unwrap();
        std::fs::write(&sub_t, "{\"step_index\":0,\"source\":\"SYSTEM_SDK\",\"type\":\"SYSTEM_MESSAGE\",\"content\":\"task\"}\n").unwrap();
        std::fs::write(parent_subs.join("sub-1.json"), "{}").unwrap();

        assert!(!antigravity_transcript_is_subagent(parent_t.to_str().unwrap()));
        assert!(antigravity_transcript_is_subagent(sub_t.to_str().unwrap()));
        assert!(antigravity_is_child_of(parent_t.to_str().unwrap(), "sub-1"));
        assert!(!antigravity_is_child_of(parent_t.to_str().unwrap(), "other-conv"));
        assert!(!antigravity_is_child_of(parent_t.to_str().unwrap(), "../escape"));
    }

    #[test]
    fn antigravity_is_system_turn_distinguishes_timer_wakeups_from_user_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("transcript.jsonl");
        let p = path.to_str().unwrap();

        // Turn 0: USER_INPUT followed by SessionStart's SYSTEM_MESSAGE is still a user turn.
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"USER_INPUT","content":"hi"}"#,
                "\n",
                r#"{"type":"SYSTEM_MESSAGE","content":"SessionStart hook"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert!(!antigravity_is_system_turn(p, Some("hi")));

        // Timer / background task wakeup after a reply: SYSTEM_MESSAGE with no USER_INPUT since PLANNER_RESPONSE.
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"USER_INPUT","content":"ci过了就合并"}"#,
                "\n",
                r#"{"type":"PLANNER_RESPONSE","content":"waiting","tool_calls":[]}"#,
                "\n",
                r#"{"type":"SYSTEM_MESSAGE","content":"timer fired"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert!(antigravity_is_system_turn(p, Some("ci过了就合并")));

        // Subagent / background wakeup where PreInvocation fires BEFORE SYSTEM_MESSAGE is flushed:
        // transcript ends at PLANNER_RESPONSE, and lastUserInput repeats the already-answered USER_INPUT.
        std::fs::write(
            &path,
            concat!(
                r#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\n我打算布局专利\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"}"#,
                "\n",
                r#"{"step_index":1,"type":"SYSTEM_MESSAGE","content":"SessionStart hook"}"#,
                "\n",
                r#"{"step_index":2,"type":"PLANNER_RESPONSE","content":"spawned subagents","tool_calls":[]}"#,
                "\n",
            ),
        )
        .unwrap();
        assert!(antigravity_is_system_turn(p, Some("我打算布局专利")));
        // A brand-new user prompt whose USER_INPUT has not flushed yet has different text.
        assert!(!antigravity_is_system_turn(p, Some("换个方向看看")));

        // A real follow-up user turn after a timer wakeup is a user turn again (even with identical text).
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"PLANNER_RESPONSE","content":"still queued","tool_calls":[]}"#,
                "\n",
                r#"{"type":"SYSTEM_MESSAGE","content":"timer fired"}"#,
                "\n",
                r#"{"type":"PLANNER_RESPONSE","content":"still queued","tool_calls":[]}"#,
                "\n",
                r#"{"type":"USER_INPUT","content":"ci过了就合并"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert!(!antigravity_is_system_turn(p, Some("ci过了就合并")));

        // Missing file safely returns false.
        assert!(!antigravity_is_system_turn(tmp.path().join("missing.jsonl").to_str().unwrap(), Some("hi")));
    }

    #[test]
    fn antigravity_last_reply_reads_the_final_planner_response() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("transcript.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"USER_INPUT","content":"hi"}"#,
                "\n",
                r#"{"type":"PLANNER_RESPONSE","content":"working","tool_calls":[{"name":"run_command"}]}"#,
                "\n",
                r#"{"type":"GENERIC","content":"ok"}"#,
                "\n",
                r#"{"type":"PLANNER_RESPONSE","content":"Done.\n::seahelm-suggest:: say hi | say bye","tool_calls":[]}"#,
                "\n",
                r#"{"type":"SYSTEM_MESSAGE","content":"hook note"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(
            antigravity_last_reply(path.to_str().unwrap()).as_deref(),
            Some("Done.\n::seahelm-suggest:: say hi | say bye")
        );

        // A planner step that still has tool calls is not the turn's reply.
        std::fs::write(
            &path,
            concat!(
                r#"{"type":"PLANNER_RESPONSE","content":"Done.\n::seahelm-suggest:: a | b","tool_calls":[]}"#,
                "\n",
                r#"{"type":"PLANNER_RESPONSE","content":"","tool_calls":[{"name":"run_command"}]}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(antigravity_last_reply(path.to_str().unwrap()), None);

        // The untruncated sibling wins when it is there.
        std::fs::write(&path, r#"{"type":"PLANNER_RESPONSE","content":"cut","tool_calls":[]}"#.to_string() + "\n").unwrap();
        std::fs::write(
            tmp.path().join("transcript_full.jsonl"),
            r#"{"type":"PLANNER_RESPONSE","content":"full reply","tool_calls":[]}"#.to_string() + "\n",
        )
        .unwrap();
        assert_eq!(antigravity_last_reply(path.to_str().unwrap()).as_deref(), Some("full reply"));
    }

    // MARK: - Cursor native payload adapter

    #[test]
    fn test_parse_cursor_stop_maps_loop_count_to_stop_hook_active() {
        let e1 = p(r#"{"hook_event_name":"stop","conversation_id":"conv_1","cursor_version":"1.7.2",
            "workspace_roots":["/tmp/wt"],"status":"completed","loop_count":0}"#).unwrap();
        assert_eq!(e1.source, "cursor");
        assert_eq!(e1.event, WebhookEventType::AgentStop);
        assert_eq!(e1.session_id, "conv_1");
        assert_eq!(e1.cwd, "/tmp/wt");
        assert_eq!(e1.data.get("stop_hook_active"), Some(&Value::Bool(false)));
        assert_eq!(e1.data_str("status"), Some("completed"));
        let e2 = p(r#"{"hook_event_name":"stop","conversation_id":"conv_1","cursor_version":"1.7.2",
            "workspace_roots":["/tmp/wt"],"status":"completed","loop_count":1}"#).unwrap();
        assert_eq!(e2.data.get("stop_hook_active"), Some(&Value::Bool(true)));
    }

    #[test]
    fn test_parse_cursor_after_agent_response_harvests_text() {
        let e = p(r#"{"hook_event_name":"afterAgentResponse","conversation_id":"conv_9",
            "cursor_version":"1.7.2","workspace_roots":["/tmp/wt"],
            "text":"Done.\n::seahelm-suggest:: run tests | open PR"}"#).unwrap();
        assert_eq!(e.source, "cursor");
        assert_eq!(e.event, WebhookEventType::AssistantResponse);
        assert_eq!(e.session_id, "conv_9");
        assert_eq!(e.cwd, "/tmp/wt");
        assert_eq!(e.data_str("text"), Some("Done.\n::seahelm-suggest:: run tests | open PR"));
        assert_eq!(WebhookEventType::AssistantResponse.agent_status(&Map::new()), AgentStatus::Unknown);
    }

    #[test]
    fn test_parse_cursor_before_submit_prompt() {
        let e = p(r#"{"hook_event_name":"beforeSubmitPrompt","conversation_id":"c","cursor_version":"1.7.2",
            "workspace_roots":["/repo"],"prompt":"hello"}"#).unwrap();
        assert_eq!(e.source, "cursor");
        assert_eq!(e.event, WebhookEventType::UserPrompt);
        assert_eq!(e.cwd, "/repo");
    }

    #[test]
    fn test_parse_cursor_session_start_yields_resumable_session_ref() {
        let e = p(r#"{"seahelm_pane_id":"pane-7","seahelm_source":"cursor","hook_event_name":"sessionStart",
            "conversation_id":"15264009-b835-46b6-90fe-6ec5c818da81","workspace_roots":["/repo"]}"#).unwrap();
        assert_eq!(e.source, "cursor");
        assert_eq!(e.event, WebhookEventType::SessionStart);
        assert_eq!(e.pane_id.as_deref(), Some("pane-7"));
        let r = AgentSessionRef::from_source(&e.source, Some(&e.session_id), None).unwrap();
        assert_eq!(r.agent, "cursor");
        assert_eq!(r.kind, Kind::Id);
        assert_eq!(r.session_id, "15264009-b835-46b6-90fe-6ec5c818da81");
    }

    // MARK: - Event → AgentStatus mapping

    #[test]
    fn test_event_to_agent_status() {
        use WebhookEventType::*;
        let none = Map::new();
        assert_eq!(SessionStart.agent_status(&none), AgentStatus::Running);
        assert_eq!(ToolUseStart.agent_status(&none), AgentStatus::Running);
        assert_eq!(ToolUseEnd.agent_status(&none), AgentStatus::Running);
        assert_eq!(ToolUseFailed.agent_status(&none), AgentStatus::Running);
        assert_eq!(AgentStop.agent_status(&none), AgentStatus::Idle);
        assert_eq!(Error.agent_status(&none), AgentStatus::Error);
        assert_eq!(StopFailure.agent_status(&none), AgentStatus::Error);
        assert_eq!(Prompt.agent_status(&none), AgentStatus::Waiting);
    }

    #[test]
    fn test_notification_level_mapping() {
        let n = WebhookEventType::Notification;
        assert_eq!(n.agent_status(&m(json!({"level": "error"}))), AgentStatus::Error);
        assert_eq!(n.agent_status(&m(json!({"level": "warning"}))), AgentStatus::Waiting);
        assert_eq!(n.agent_status(&m(json!({"level": "info"}))), AgentStatus::Unknown);
        assert_eq!(n.agent_status(&Map::new()), AgentStatus::Unknown);
    }

    #[test]
    fn test_parse_claude_code_subagent_stop() {
        let e = p(r#"{"hook_event_name":"SubagentStop","session_id":"sess_abc","cwd":"/tmp/project"}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::SubagentStop);
        assert_eq!(e.source, "claude-code");
    }

    // MARK: - Invalid JSON

    #[test]
    fn test_parse_invalid_json() {
        assert!(p("not json").is_err());
    }

    #[test]
    fn test_parse_unknown_event_type() {
        assert_eq!(
            p(r#"{"source":"test","session_id":"s","event":"unknown_event","cwd":"/tmp"}"#),
            Err(ParseError::UnknownEventType("unknown_event".into()))
        );
    }

    #[test]
    fn test_parse_unknown_claude_hook_type() {
        assert!(p(r#"{"hook_event_name":"UnknownHook","session_id":"s","cwd":"/tmp"}"#).is_err());
    }

    // WebhookSuggestEventTests

    #[test]
    fn test_parses_suggest_event_with_options() {
        let e = p(r#"{"source":"seahelm-suggest","session_id":"s1","event":"suggest",
            "cwd":"/repo/feat-x","data":{"options":["run tests","open PR"]}}"#).unwrap();
        assert_eq!(e.event, WebhookEventType::Suggest);
        assert_eq!(e.cwd, "/repo/feat-x");
        assert_eq!(e.data.get("options"), Some(&json!(["run tests", "open PR"])));
    }

    #[test]
    fn test_suggest_status_is_unknown() {
        assert_eq!(WebhookEventType::Suggest.agent_status(&Map::new()), AgentStatus::Unknown);
    }

    #[test]
    fn wire_names_round_trip() {
        for t in WebhookEventType::ALL {
            assert_eq!(WebhookEventType::from_wire(t.as_str()), Some(t));
        }
    }
}
