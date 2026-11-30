//! What the user did on page cards, waiting to reach the agent that drew
//! them (docs/superpowers/specs/2026-11-29-page-cards-design.md).
//!
//! An action reaches its agent the first way that fits: a `seahelm card
//! wait` already waiting on that card; the agent's next PostToolUse hook
//! (mid-turn) or its Stop hook (blocking the turn's end so it reads it); or,
//! once the agent sits idle at its prompt, typed into the pane. This module
//! only keeps the queue and words the text; the core decides which way and
//! performs it. Pure: every timing rule takes `now`.

use std::collections::HashMap;

use serde_json::{json, Value};

use seahelm_core_types::Timestamp;

/// One thing the user did on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageAction {
    pub card_id: String,
    pub page_id: String,
    /// Per card, from 1: the agent can tell a repeat from a new action.
    pub seq: u64,
    pub action: String,
    pub data: Value,
    pub at: Timestamp,
}

impl PageAction {
    pub fn to_json(&self) -> Value {
        json!({"card_id": self.card_id, "page_id": self.page_id, "seq": self.seq, "action": self.action, "data": self.data, "at": self.at})
    }
}

/// Undelivered actions older than this are dropped: whatever they asked
/// for is stale.
pub const MAX_AGE: f64 = 24.0 * 60.0 * 60.0;
/// Data longer than this goes to a file the message names, so a form's
/// contents do not flood the agent's prompt line.
pub const INLINE_DATA: usize = 500;

#[derive(Default)]
pub struct PageActions {
    /// By pane (seahelmd session), oldest first.
    queues: HashMap<String, Vec<PageAction>>,
    seqs: HashMap<String, u64>,
    /// Cards a `seahelm card wait` is waiting on, with how many waiters.
    waited: HashMap<String, usize>,
}

impl PageActions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue an action for the pane whose agent drew the card.
    pub fn push(&mut self, pane: &str, card_id: &str, page_id: &str, action: &str, data: Value, now: Timestamp) -> PageAction {
        let seq = self.seqs.entry(card_id.to_string()).or_insert(0);
        *seq += 1;
        let a = PageAction { card_id: card_id.into(), page_id: page_id.into(), seq: *seq, action: action.into(), data, at: now };
        self.queues.entry(pane.to_string()).or_default().push(a.clone());
        a
    }

    /// Whether a `card wait` is waiting on this card: its actions are its.
    pub fn is_waited(&self, card_id: &str) -> bool {
        self.waited.get(card_id).is_some_and(|n| *n > 0)
    }

    pub fn wait_begin(&mut self, card_id: &str) {
        *self.waited.entry(card_id.to_string()).or_insert(0) += 1;
    }

    pub fn wait_end(&mut self, card_id: &str) {
        if let Some(n) = self.waited.get_mut(card_id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.waited.remove(card_id);
            }
        }
    }

    /// Everything queued for one card (for `card wait`).
    pub fn take_card(&mut self, card_id: &str) -> Vec<PageAction> {
        let mut out = Vec::new();
        for q in self.queues.values_mut() {
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(q).into_iter().partition(|a| a.card_id == card_id);
            *q = rest;
            out.extend(mine);
        }
        self.queues.retain(|_, q| !q.is_empty());
        out
    }

    /// Everything queued for a pane's agent, less what a `card wait` is
    /// waiting for.
    pub fn take_pane(&mut self, pane: &str) -> Vec<PageAction> {
        let Some(q) = self.queues.get_mut(pane) else { return Vec::new() };
        let waited = &self.waited;
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(q).into_iter().partition(|a| !waited.get(&a.card_id).is_some_and(|n| *n > 0));
        *q = rest;
        if q.is_empty() {
            self.queues.remove(pane);
        }
        mine
    }

    /// Panes with an action that has waited at least `age` seconds and no
    /// waiter to take it: the ones to type into once their agent is idle.
    pub fn due_panes(&self, now: Timestamp, age: f64) -> Vec<String> {
        let mut out: Vec<String> = self
            .queues
            .iter()
            .filter(|(_, q)| q.iter().any(|a| now - a.at >= age && !self.is_waited(&a.card_id)))
            .map(|(p, _)| p.clone())
            .collect();
        out.sort();
        out
    }

    /// A card that went: its undelivered actions go with it.
    pub fn drop_card(&mut self, card_id: &str) {
        for q in self.queues.values_mut() {
            q.retain(|a| a.card_id != card_id);
        }
        self.queues.retain(|_, q| !q.is_empty());
        self.seqs.remove(card_id);
    }

    /// Drop actions past [`MAX_AGE`] and those of cards no longer up.
    pub fn sweep(&mut self, now: Timestamp, live: impl Fn(&str) -> bool) {
        for q in self.queues.values_mut() {
            q.retain(|a| now - a.at < MAX_AGE && live(&a.card_id));
        }
        self.queues.retain(|_, q| !q.is_empty());
        self.seqs.retain(|id, _| live(id));
    }
}

/// One action as a line the agent reads: `[seahelm card <page> #<seq>]
/// <action> <data>`, the data inline when short, else in the file `spill`
/// writes (or, if that fails, cut).
pub fn line(a: &PageAction, spill: &mut impl FnMut(&PageAction) -> Option<String>) -> String {
    let head = format!("[seahelm card {} #{}] {}", a.page_id, a.seq, a.action);
    if a.data.is_null() {
        return head;
    }
    let data = a.data.to_string();
    if data.len() <= INLINE_DATA {
        return format!("{head} {data}");
    }
    match spill(a) {
        Some(path) => format!("{head} (data: {path})"),
        None => {
            let cut: String = data.chars().take(INLINE_DATA).collect();
            format!("{head} {cut}… (cut)")
        }
    }
}

/// The lines for several actions, one per line.
pub fn lines(actions: &[PageAction], spill: &mut impl FnMut(&PageAction) -> Option<String>) -> String {
    actions.iter().map(|a| line(a, spill)).collect::<Vec<_>>().join("\n")
}

/// What a hook hands an agent mid-turn or at its turn's end: the actions,
/// with one line saying what they are.
pub fn hook_context(actions: &[PageAction], spill: &mut impl FnMut(&PageAction) -> Option<String>) -> String {
    format!(
        "The user acted on a page card you showed (seahelm). Take it into account in what you are doing now:\n{}",
        lines(actions, spill)
    )
}

/// The hook answer that delivers `text`, in the agent's own shape: added
/// context after a tool call, or a blocked Stop whose reason the agent
/// reads before its turn may end. Only Claude Code and Codex take these;
/// other agents get their actions typed when idle.
pub fn hook_output(source: &str, event: &str, text: &str) -> Option<String> {
    if !matches!(source, "claude-code" | "codex") {
        return None;
    }
    let v = match event {
        "PostToolUse" => json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": text}}),
        "Stop" => json!({"decision": "block", "reason": text}),
        _ => return None,
    };
    Some(v.to_string())
}

/// Whether a hook event can carry page actions back to its agent.
pub fn delivers(source: &str, event: &str) -> bool {
    hook_output(source, event, "").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_spill(_: &PageAction) -> Option<String> {
        None
    }

    #[test]
    fn sequences_are_per_card_and_panes_queue_in_order() {
        let mut q = PageActions::new();
        let a = q.push("p1", "c-1", "plan", "pick", json!({"plan": "B"}), 10.0);
        let b = q.push("p1", "c-1", "plan", "pick", json!({"plan": "A"}), 11.0);
        let c = q.push("p1", "c-2", "form", "submit", Value::Null, 12.0);
        assert_eq!((a.seq, b.seq, c.seq), (1, 2, 1));
        let got = q.take_pane("p1");
        assert_eq!(got.iter().map(|a| a.action.as_str()).collect::<Vec<_>>(), ["pick", "pick", "submit"]);
        assert!(q.take_pane("p1").is_empty());
    }

    #[test]
    fn a_waiter_keeps_its_cards_actions_from_the_pane() {
        let mut q = PageActions::new();
        q.wait_begin("c-1");
        q.push("p1", "c-1", "plan", "pick", Value::Null, 10.0);
        q.push("p1", "c-2", "form", "submit", Value::Null, 10.0);
        assert_eq!(q.due_panes(20.0, 1.5), ["p1"]);
        let pane = q.take_pane("p1");
        assert_eq!(pane.len(), 1);
        assert_eq!(pane[0].card_id, "c-2");
        // Only the waited card's action is left, and it is not due to type.
        assert!(q.due_panes(20.0, 1.5).is_empty());
        assert_eq!(q.take_card("c-1").len(), 1);
        q.wait_end("c-1");
        assert!(!q.is_waited("c-1"));
    }

    #[test]
    fn due_waits_for_the_hooks_first() {
        let mut q = PageActions::new();
        q.push("p1", "c-1", "plan", "pick", Value::Null, 10.0);
        assert!(q.due_panes(10.5, 1.5).is_empty());
        assert_eq!(q.due_panes(11.6, 1.5), ["p1"]);
    }

    #[test]
    fn dropped_and_stale_actions_go() {
        let mut q = PageActions::new();
        q.push("p1", "c-1", "plan", "pick", Value::Null, 10.0);
        q.push("p1", "c-2", "plan", "pick", Value::Null, 10.0);
        q.drop_card("c-1");
        assert_eq!(q.take_pane("p1").len(), 1);
        q.push("p1", "c-3", "plan", "pick", Value::Null, 10.0);
        q.sweep(10.0 + MAX_AGE, |_| true);
        assert!(q.take_pane("p1").is_empty());
        q.push("p1", "c-4", "plan", "pick", Value::Null, 10.0);
        q.sweep(11.0, |id| id != "c-4");
        assert!(q.take_pane("p1").is_empty());
    }

    #[test]
    fn lines_inline_short_data_and_spill_long() {
        let mut q = PageActions::new();
        let short = q.push("p", "c-1", "plan", "pick", json!({"plan": "B"}), 1.0);
        assert_eq!(line(&short, &mut no_spill), r#"[seahelm card plan #1] pick {"plan":"B"}"#);
        let bare = q.push("p", "c-1", "plan", "close", Value::Null, 1.0);
        assert_eq!(line(&bare, &mut no_spill), "[seahelm card plan #2] close");
        let long = q.push("p", "c-1", "plan", "submit", json!({"text": "x".repeat(800)}), 1.0);
        let mut spill = |_: &PageAction| Some("/tmp/a.json".to_string());
        assert_eq!(line(&long, &mut spill), "[seahelm card plan #3] submit (data: /tmp/a.json)");
        let cut = line(&long, &mut no_spill);
        assert!(cut.ends_with("… (cut)") && cut.len() < 600);
    }

    #[test]
    fn hook_shapes_per_agent_and_event() {
        let post: Value = serde_json::from_str(&hook_output("claude-code", "PostToolUse", "hi").unwrap()).unwrap();
        assert_eq!(post["hookSpecificOutput"]["additionalContext"], "hi");
        let stop: Value = serde_json::from_str(&hook_output("codex", "Stop", "hi").unwrap()).unwrap();
        assert_eq!((stop["decision"].as_str(), stop["reason"].as_str()), (Some("block"), Some("hi")));
        assert!(hook_output("cursor", "Stop", "hi").is_none());
        assert!(hook_output("claude-code", "UserPromptSubmit", "hi").is_none());
        assert!(delivers("codex", "PostToolUse") && !delivers("opencode", "Stop"));
    }
}
