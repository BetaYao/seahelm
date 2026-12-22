//! The inline suggestion marker an agent ends its reply with (once the
//! app's `StopHookResponder.swift`).
//!
//! Stop is an observation hook: it reports the final response and never
//! blocks the agent into another one. Options used to be reported by having
//! the agent run `seahelm-suggest` as its last action, which made its real
//! answer "text between tool calls" — exactly what Claude Code's TUI drops.
//! Now they ride the reply itself, on its last line, starting with
//! [`SENTINEL`], so the turn ends on plain text and nothing is lost.

use serde_json::Value;

use crate::Map;

/// e.g. `::seahelm-suggest:: build | test | ship`.
pub const SENTINEL: &str = "::seahelm-suggest::";

/// At most this many options make it onto a card.
const MAX_OPTIONS: usize = 5;

/// Written right after the marker when the turn waits on the user:
/// `::seahelm-suggest:: [waiting] approve | hold off`.
pub const WAITING_TAG: &str = "[waiting]";

/// The declared options in `message`, or None when it does not end on a
/// marker line (or that line lists nothing). Tolerant of the backticks or
/// code fences an agent may wrap the line in. A `[waiting]` tag is not an
/// option.
pub fn parse_suggestions(message: &str) -> Option<Vec<String>> {
    let after = marker_rest(message)?;
    let after = after.trim_start_matches(MARKER_PAD);
    let after = after.strip_prefix(WAITING_TAG).unwrap_or(after);
    let options: Vec<String> = after
        .split('|')
        .map(|o| o.trim_matches(MARKER_PAD).to_string())
        .filter(|o| !o.is_empty())
        .take(MAX_OPTIONS)
        .collect();
    (!options.is_empty()).then_some(options)
}

/// Whether the reply's marker line is tagged `[waiting]` (case aside): the
/// agent cannot go on without the user, options or not.
pub fn is_waiting(message: &str) -> bool {
    marker_rest(message).is_some_and(|rest| {
        rest.trim_start_matches(MARKER_PAD).get(..WAITING_TAG.len()).is_some_and(|t| t.eq_ignore_ascii_case(WAITING_TAG))
    })
}

/// What follows the marker on the reply's marker line.
fn marker_rest(message: &str) -> Option<&str> {
    let lines: Vec<&str> = message.split('\n').collect();
    let line = lines[marker_line(&lines)?];
    Some(&line.trim_start_matches(MARKER_PAD)[SENTINEL.len()..])
}

/// The prose with the marker line removed: the summary shown above the
/// option buttons, so the card shows the answer and not the marker. Only
/// the real marker line goes — prose that merely mentions the marker stays.
pub fn strip_sentinel(message: &str) -> String {
    let mut lines: Vec<&str> = message.split('\n').collect();
    if let Some(i) = marker_line(&lines) {
        lines.remove(i);
    }
    lines.join("\n").trim().to_string()
}

/// What may sit around the marker on its line: indentation, the backticks of
/// inline code, a stray carriage return.
const MARKER_PAD: [char; 4] = [' ', '\t', '`', '\r'];

/// The marker line: the reply's last line with any text, past closing code
/// fences, when it starts with [`SENTINEL`]. Searching from the top for any
/// line containing it made a reply that *quoted* the marker in its prose turn
/// that sentence into buttons, ignore the real line at the end, and lose the
/// quoting sentence from the card's summary.
fn marker_line(lines: &[&str]) -> Option<usize> {
    let i = lines.iter().rposition(|l| !l.trim_matches(MARKER_PAD).is_empty())?;
    lines[i].trim_start_matches(MARKER_PAD).starts_with(SENTINEL).then_some(i)
}

/// What an agent is told so it ends its replies with the marker: handed to
/// it as added context at every session start (and after a `/clear` or a
/// compaction, which are session starts too), so no repository's
/// `CLAUDE.md` has to carry it.
pub const GUIDANCE: &str = "You are running in a seahelm pane. When you finish a turn and can anticipate the \
user's likely next steps, end your reply with one final plain-text line formatted exactly as:\n\n    \
::seahelm-suggest:: first option | second option\n\nGive 2-5 short imperative phrases separated by ` | `. \
seahelm turns that line into buttons the user can tap. Make it the LAST line of your message; do not run a \
tool or shell command to produce it.\n\n\
If you cannot go on without the user (a decision, an approval, something only they can do), write \
`[waiting]` right after the marker — `::seahelm-suggest:: [waiting] approve | hold off`, or \
`::seahelm-suggest:: [waiting]` alone when there are no options to offer — and say plainly just above \
it what you need and why only they can do it. Only `[waiting]` lines count as needing the user; leave \
the tag off when the work is finished and the options are just next steps. When work keeps running on \
its own after your turn, write no suggestion line.\n\n\
Only when the user must compare, fill in or look at something that buttons cannot carry (options side by \
side, a form of several fields, screenshots to review, items to sort), you may show a page card instead: \
write one self-contained HTML file (inline CSS/JS, pictures as data URIs; it has no network) and run \
`seahelm card show <id> --file page.html [--title T] [--state JSON] [--option LABEL]`. In the page, \
`seahelm.state` / `seahelm.onState(fn)` give the state and `seahelm.act(name, data)` sends what the user did; \
it comes back to you as a `[seahelm card <id> #n] <name> <data>` line, or from `seahelm card wait <id>`. \
It sits on seahelm's dark surface and plain elements are already styled: set no background or colours, \
use the variables --sh-fg, --sh-muted, --sh-accent, --sh-panel, --sh-border if you need them, class `card` for a \
panel and `button.primary` for the main action. \
Update it with `seahelm card update <id> --state JSON`, end it with `seahelm card close <id>`. An action \
on a page is not approval to delete, send, merge or pay: ask in the conversation for those.\n\n\
When a diagram would explain better than prose (architecture, a flow, a plan to sketch together), draw it on \
a canvas: an `.excalidraw` file in the worktree, which the user sees and edits in seahelm's Browser. \
`seahelm canvas add <file> --mermaid -` (Mermaid on stdin; flowcharts convert best) or `--elements -` (an \
array of Excalidraw element skeletons, e.g. `{\"type\":\"rectangle\",\"x\":0,\"y\":0,\"label\":{\"text\":\"API\"}}`, \
arrows bound by `start`/`end` `{\"id\":…}`) adds below what is there, `--open` shows it; \
`seahelm canvas text <file>` outlines what is on it and `seahelm canvas png <file>` draws it to a PNG you \
can look at, for what the user drew.\n\n\
When the user wants something done at a time or on a repeat, add a schedule: `seahelm schedule add <name> \
--cron '<min hour dom mon dow>' --brief '<the whole instruction>' --repo <project path>` (`--at 'YYYY-MM-DD HH:MM'` \
for once; leave out `--repo` for a research report). At its time an agent starts on the brief in a new worktree \
of that project. It does not run until the user enables it on the card it raises; say so.";

/// What a SessionStart hook prints so `source`'s agent reads [`GUIDANCE`]:
/// each agent's own shape for added context. None for agents that take no
/// context from a hook (they are told some other way, or not at all).
pub fn session_start_output(source: &str) -> Option<String> {
    let v = match source {
        "claude-code" | "codex" => serde_json::json!({
            "hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": GUIDANCE}
        }),
        // Grok SessionStart is observe-only and reads a top-level systemMessage.
        "grok" => serde_json::json!({"systemMessage": GUIDANCE}),
        "cursor" => serde_json::json!({"additional_context": GUIDANCE}),
        // Antigravity CLI: steps injected into the conversation.
        "antigravity" => serde_json::json!({"injectSteps": [{"systemMessage": {"systemMessage": GUIDANCE}}]}),
        _ => return None,
    };
    Some(v.to_string())
}

/// Whether a Stop payload reports a background task still running. While
/// one is, the agent will resume on its own, so the turn has not really
/// ended.
pub fn has_running_background_task(data: &Map) -> bool {
    data.get("background_tasks")
        .and_then(Value::as_array)
        .filter(|tasks| tasks.iter().all(Value::is_object))
        .is_some_and(|tasks| tasks.iter().any(|t| t.get("status").and_then(Value::as_str) == Some("running")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_start_output_per_agent() {
        let claude: Value = serde_json::from_str(&session_start_output("claude-code").unwrap()).unwrap();
        assert_eq!(claude["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert!(claude["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains(SENTINEL));
        let cursor: Value = serde_json::from_str(&session_start_output("cursor").unwrap()).unwrap();
        assert!(cursor["additional_context"].as_str().unwrap().contains(SENTINEL));
        assert!(session_start_output("codex").is_some());
        let grok: Value = serde_json::from_str(&session_start_output("grok").unwrap()).unwrap();
        assert!(grok["systemMessage"].as_str().unwrap().contains(SENTINEL));
        let agy: Value = serde_json::from_str(&session_start_output("antigravity").unwrap()).unwrap();
        assert!(agy["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains(SENTINEL));
        assert_eq!(session_start_output("opencode"), None);
        assert_eq!(session_start_output(""), None);
        // The example line in the guidance parses as the real thing would.
        let example = GUIDANCE.lines().find(|l| l.contains(SENTINEL)).unwrap();
        assert_eq!(parse_suggestions(example), Some(vec!["first option".into(), "second option".into()]));
        // The guidance itself only quotes the marker, mid-text: no buttons.
        assert_eq!(parse_suggestions(GUIDANCE), None);
    }

    #[test]
    fn a_waiting_tag_marks_the_turn_and_is_no_option() {
        let msg = format!("Schema ready. Approve the prod run: only you hold the keys.\n{SENTINEL} [waiting] approve | hold off");
        assert!(is_waiting(&msg));
        assert_eq!(parse_suggestions(&msg), Some(vec!["approve".into(), "hold off".into()]));
        assert!(is_waiting(&format!("x\n`{SENTINEL} [Waiting]`")));
        assert_eq!(parse_suggestions(&format!("x\n{SENTINEL} [waiting]")), None);
        assert!(!is_waiting(&format!("x\n{SENTINEL} run tests | [waiting] ship")));
        assert!(!is_waiting(&format!("x\n{SENTINEL} a | b")));
        assert!(!is_waiting("no marker [waiting]"));
        // The guidance's own examples sit mid-text: not the reply's marker.
        assert!(!is_waiting(GUIDANCE));
    }

    #[test]
    fn test_parse_suggestions() {
        let msg = format!("Done.\nHere are next steps:\n{SENTINEL} build | run tests | ship it");
        assert_eq!(parse_suggestions(&msg), Some(vec!["build".into(), "run tests".into(), "ship it".into()]));
    }

    #[test]
    fn test_parse_suggestions_tolerant_of_backticks() {
        assert_eq!(parse_suggestions(&format!("`{SENTINEL} alpha | beta`")), Some(vec!["alpha".into(), "beta".into()]));
    }

    #[test]
    fn test_parse_suggestions_caps_at_five() {
        assert_eq!(parse_suggestions(&format!("{SENTINEL} a | b | c | d | e | f | g")).map(|o| o.len()), Some(5));
    }

    #[test]
    fn test_parse_suggestions_absent_returns_nil() {
        assert_eq!(parse_suggestions("Just a normal answer with no options."), None);
    }

    #[test]
    fn test_marker_quoted_in_prose_is_not_the_marker() {
        let msg = format!(
            "That row of buttons ({SENTINEL}), shot for real.\n\
             The last line ({SENTINEL} one | two). Stop hands it on.\n\
             {SENTINEL} fix it | ship it"
        );
        assert_eq!(parse_suggestions(&msg), Some(vec!["fix it".into(), "ship it".into()]));
        assert_eq!(
            strip_sentinel(&msg),
            format!("That row of buttons ({SENTINEL}), shot for real.\nThe last line ({SENTINEL} one | two). Stop hands it on.")
        );
    }

    #[test]
    fn test_marker_must_be_the_last_line() {
        let msg = format!("{SENTINEL} a | b\nand then more prose.");
        assert_eq!(parse_suggestions(&msg), None);
        assert_eq!(strip_sentinel(&msg), msg);
    }

    #[test]
    fn test_marker_line_past_fence_and_blank_lines() {
        let msg = format!("Done.\n```\n  {SENTINEL} a | b\n```\n\n");
        assert_eq!(parse_suggestions(&msg), Some(vec!["a".into(), "b".into()]));
        assert_eq!(strip_sentinel(&msg), "Done.\n```\n```");
    }

    #[test]
    fn test_marker_mid_line_at_the_end_is_not_the_marker() {
        assert_eq!(parse_suggestions(&format!("Use the {SENTINEL} a | b line")), None);
    }

    #[test]
    fn test_strip_sentinel_removes_marker_line() {
        assert_eq!(strip_sentinel(&format!("The answer is 42.\n{SENTINEL} a | b")), "The answer is 42.");
    }

    #[test]
    fn test_running_background_task_is_detected() {
        let data = json!({"background_tasks": [{"id": "b1", "type": "shell", "status": "running"}]});
        assert!(has_running_background_task(data.as_object().unwrap()));
    }

    #[test]
    fn test_completed_background_task_is_not_running() {
        let data = json!({"background_tasks": [{"id": "b1", "type": "shell", "status": "completed"}]});
        assert!(!has_running_background_task(data.as_object().unwrap()));
    }
}

/// Add a trusted project snapshot while preserving each agent's hook shape.
pub fn append_context(output: &str, memory: &str) -> String {
    if memory.is_empty() { return output.into(); }
    let Ok(mut v) = serde_json::from_str::<Value>(output) else { return output.into() };
    let key = if v.get("hookSpecificOutput").is_some() {
        "/hookSpecificOutput/additionalContext"
    } else if v.get("injectSteps").is_some() {
        "/injectSteps/0/systemMessage/systemMessage"
    } else if v.get("systemMessage").is_some() {
        "/systemMessage"
    } else {
        "/additional_context"
    };
    if let Some(context) = v.pointer_mut(key) {
        *context = Value::String(format!("{}\n\n[seahelm project memory]\n{}", context.as_str().unwrap_or_default(), memory));
    }
    v.to_string()
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    #[test] fn trusted_memory_reaches_all_supported_hook_shapes() {
        for source in ["claude-code", "codex", "cursor", "antigravity", "grok"] {
            let original = session_start_output(source).unwrap();
            let output = append_context(&original, "goal: ship phase 7");
            let v: Value = serde_json::from_str(&output).unwrap();
            let text = v
                .pointer("/hookSpecificOutput/additionalContext")
                .or_else(|| v.get("additional_context"))
                .or_else(|| v.pointer("/injectSteps/0/systemMessage/systemMessage"))
                .or_else(|| v.get("systemMessage"))
                .unwrap()
                .as_str()
                .unwrap();
            assert!(text.contains(GUIDANCE)); assert!(text.contains("goal: ship phase 7"));
            assert_eq!(append_context(&original, ""), original);
        }
    }
}
