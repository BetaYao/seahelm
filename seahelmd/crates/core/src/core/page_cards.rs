//! Page cards in the core: the `cards.page.*` RPCs an agent calls through
//! `seahelm card`, the read clients use to draw a page (`cards.page`), the
//! user's actions on it (`cards.answer {id, action, data}`), and getting
//! those actions back to the agent — a waiting `card wait`, the agent's
//! PostToolUse / Stop hook, or typed once it is idle
//! (docs/superpowers/specs/2026-11-29-page-cards-design.md).
//!
//! Who owns a page is the pane the calling process runs in, read from its
//! ancestry by the socket layer (`_owner_pane`, set by `call_from`, never
//! taken from the caller).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use seahelm_core_registry::cards::{CardKind, Input, ShowPage};
use seahelm_core_registry::page_actions::{self, PageAction};
use seahelm_core_types::{now, AgentStatus, Timestamp};

use super::{press, str_param, strings, Core, State};
use crate::rpc::{RpcError, RpcResult};

/// The param `call_from` sets to the caller's pane; anything a caller sent
/// under this name is overwritten.
pub(super) const OWNER: &str = "_owner_pane";
/// One document, everything inline: big enough for a page with pictures as
/// data URIs, small enough for the gateway's socket and a phone.
pub const MAX_HTML: usize = 512 * 1024;
pub const MAX_STATE: usize = 256 * 1024;
pub const MAX_DATA: usize = 64 * 1024;
/// How long a queued action waits for the agent's own hooks before it is
/// typed into an idle pane.
const TYPE_AFTER: f64 = 1.5;

/// The methods an agent calls about its own pages: the core files them
/// under the caller's pane.
pub(super) fn owned(method: &str) -> bool {
    matches!(method, "cards.page.show" | "cards.page.update" | "cards.page.close" | "cards.page.wait")
}

/// Put the caller's pane on an owned call, over whatever it sent there.
pub(super) fn set_owner(method: &str, params: &mut Value, pane: impl FnOnce() -> Option<String>) {
    if !owned(method) {
        return;
    }
    if let Some(o) = params.as_object_mut() {
        o.remove(OWNER);
        if let Some(pane) = pane() {
            o.insert(OWNER.into(), json!(pane));
        }
    }
}

fn page_id(p: &Value) -> Result<String, RpcError> {
    let id = str_param(p, "page_id").ok_or_else(|| RpcError::invalid_params("page_id required"))?;
    let ok = id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        return Err(RpcError::invalid_params("page_id: letters, digits, - _ . (at most 64)"));
    }
    Ok(id)
}

fn owner(p: &Value) -> Result<String, RpcError> {
    str_param(p, OWNER).ok_or_else(|| RpcError::invalid_params("page cards are shown from inside a seahelm pane, by the agent running there"))
}

fn sized(v: &Value, max: usize, what: &str) -> Result<(), RpcError> {
    if v.to_string().len() > max {
        return Err(RpcError::invalid_params(format!("{what} is over {} KB", max / 1024)));
    }
    Ok(())
}

/// Where long action data is written for the agent to read.
fn spill(a: &PageAction) -> Option<String> {
    let dir = crate::rpc::config_dir().join("cards").join("actions");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{}-{}.json", a.card_id, a.seq));
    std::fs::write(&path, serde_json::to_vec_pretty(&a.data).ok()?).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// Type actions into an agent's prompt and submit them.
fn type_into(pane: &str, actions: &[PageAction]) {
    let text = page_actions::lines(actions, &mut spill);
    if let Err(e) = press(pane, &[Input::Bytes(text), Input::Submit], true) {
        eprintln!("seahelm-core: page actions for {pane} not typed: {e}");
    }
}

/// Whether the pane's agent sits at its prompt, ready to read a typed line:
/// idle, and an agent (never a shell, which would run the line).
fn ready_to_type(st: &State, pane: &str) -> bool {
    st.registry.pane(pane).is_some_and(|i| i.status == AgentStatus::Idle && i.agent_type.is_ai_agent())
}

impl Core {
    pub(super) fn page_call(&self, method: &str, p: &Value, now: Timestamp) -> RpcResult {
        match method {
            "cards.page.show" => self.page_show(p, now),
            "cards.page.update" => self.page_update(p),
            "cards.page.close" => self.page_close(p, now),
            "cards.page.wait" => self.page_wait(p),
            _ => self.page_get(p),
        }
    }

    /// The caller's pane as the registry knows it.
    fn owner_pane(st: &State, p: &Value) -> Result<String, RpcError> {
        let name = owner(p)?;
        st.registry.resolve(Some(&name), "").ok_or_else(|| RpcError::invalid_params(format!("seahelm-core does not know pane {name} yet")))
    }

    fn page_show(&self, p: &Value, now: Timestamp) -> RpcResult {
        let page_id = page_id(p)?;
        let html = str_param(p, "html").ok_or_else(|| RpcError::invalid_params("html required"))?;
        if html.len() > MAX_HTML {
            return Err(RpcError::invalid_params(format!("the page is over {} KB; put pictures in small and data in state", MAX_HTML / 1024)));
        }
        let state = p.get("state").filter(|s| !s.is_null()).cloned();
        if let Some(s) = &state {
            sized(s, MAX_STATE, "state")?;
        }
        let options: Vec<String> = strings(p, "options").into_iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).take(6).collect();
        self.with_change(|st| {
            let pane = Self::owner_pane(st, p)?;
            let info = st.registry.pane(&pane).cloned().ok_or_else(|| RpcError::invalid_params("no such pane"))?;
            let id = st.cards.show_page(
                ShowPage {
                    pane,
                    alias: info.alias,
                    worktree_path: info.worktree_path,
                    branch: info.branch,
                    project: info.project,
                    page_id: page_id.clone(),
                    title: str_param(p, "title").unwrap_or_default(),
                    html,
                    state,
                    options,
                },
                now,
            );
            st.publish_cards();
            Ok(json!({"id": id, "page_id": page_id}))
        })
    }

    fn page_update(&self, p: &Value) -> RpcResult {
        let page_id = page_id(p)?;
        let state = p.get("state").cloned();
        if let Some(s) = &state {
            sized(s, MAX_STATE, "state")?;
        }
        let html = str_param(p, "html");
        if html.as_ref().is_some_and(|h| h.len() > MAX_HTML) {
            return Err(RpcError::invalid_params(format!("the page is over {} KB", MAX_HTML / 1024)));
        }
        let changed = self.with_change(|st| {
            let pane = Self::owner_pane(st, p)?;
            let id = st.cards.update_page(&pane, &page_id, state, html, str_param(p, "title")).ok_or_else(|| RpcError::invalid_params(format!("no page {page_id} is up")))?;
            st.publish_cards();
            Ok::<_, RpcError>(id)
        })?;
        self.changed.notify_all();
        Ok(json!({"id": changed, "page_id": page_id}))
    }

    fn page_close(&self, p: &Value, now: Timestamp) -> RpcResult {
        let page_id = page_id(p)?;
        let id = self.with_change(|st| {
            let pane = Self::owner_pane(st, p)?;
            let id = st.cards.close_page(&pane, &page_id, now).ok_or_else(|| RpcError::invalid_params(format!("no page {page_id} is up")))?;
            st.page_actions.drop_card(&id);
            st.publish_cards();
            Ok::<_, RpcError>(id)
        })?;
        self.changed.notify_all();
        Ok(json!({"id": id, "closed": true}))
    }

    /// `cards.page.wait {page_id, timeout_ms}`: the next actions on one of
    /// the caller's pages. While it waits, that page's actions are its own:
    /// no hook or typing takes them.
    fn page_wait(&self, p: &Value) -> RpcResult {
        let page_id = page_id(p)?;
        let ms = p.get("timeout_ms").and_then(Value::as_u64).unwrap_or(600_000).min(3_600_000);
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut st = self.lock();
        let pane = Self::owner_pane(&st, p)?;
        let card = st.cards.page_card(&pane, &page_id).map(|c| c.id.clone()).ok_or_else(|| RpcError::invalid_params(format!("no page {page_id} is up")))?;
        st.page_actions.wait_begin(&card);
        let reply = loop {
            let got = st.page_actions.take_card(&card);
            if !got.is_empty() {
                break json!({"actions": got.iter().map(PageAction::to_json).collect::<Vec<_>>()});
            }
            if st.cards.get(&card).is_none() {
                break json!({"actions": [], "closed": true});
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break json!({"actions": [], "timed_out": true});
            }
            st = self.changed.wait_timeout(st, left.min(Duration::from_millis(500))).unwrap_or_else(|e| e.into_inner()).0;
        };
        st.page_actions.wait_end(&card);
        Ok(reply)
    }

    /// `cards.page {id}`: what a client needs to draw the page.
    fn page_get(&self, p: &Value) -> RpcResult {
        let id = str_param(p, "id").ok_or_else(|| RpcError::invalid_params("id required"))?;
        let st = self.lock();
        let card = st.cards.get(&id).filter(|c| c.kind == CardKind::Page).ok_or_else(|| RpcError::invalid_params("no such page card"))?;
        let page = card.page.as_ref().ok_or_else(|| RpcError::invalid_params("no such page card"))?;
        Ok(json!({
            "id": card.id, "page_id": page.page_id, "title": page.title, "html": page.html,
            "state": page.state, "rev": page.rev, "state_rev": page.state_rev,
            "pane_session_key": card.pane,
        }))
    }

    /// The user acted on a page: queue it for the agent and deliver it now
    /// when the agent sits idle at its prompt.
    pub(super) fn page_act(&self, id: &str, action: &str, data: Value, now: Timestamp) -> RpcResult {
        sized(&data, MAX_DATA, "action data")?;
        let (seq, typed) = self.with_change(|st| {
            let answer = st.cards.act(id, action, data).map_err(RpcError::invalid_params)?;
            let seahelm_core_registry::cards::Answer::Action { card, action, data } = answer else { unreachable!() };
            let page_id = card.page.as_ref().map(|p| p.page_id.clone()).unwrap_or_default();
            let a = st.page_actions.push(&card.pane, &card.id, &page_id, &action, data, now);
            let typed = if !st.page_actions.is_waited(&card.id) && ready_to_type(st, &card.pane) {
                Some((card.pane.clone(), st.page_actions.take_pane(&card.pane)))
            } else {
                None
            };
            Ok::<_, RpcError>((a.seq, typed))
        })?;
        self.changed.notify_all();
        let how = match typed {
            Some((pane, actions)) if !actions.is_empty() => {
                type_into(&pane, &actions);
                "typed"
            }
            _ => "queued",
        };
        Ok(json!({"ok": true, "seq": seq, "delivery": how}))
    }

    /// What a PostToolUse or Stop hook hands back to its agent: the page
    /// actions waiting for that pane, in the agent's shape.
    pub(super) fn page_hook_output(&self, p: &Value) -> Option<String> {
        let event = p.get("hook_event_name").and_then(Value::as_str)?;
        let source = p.get("seahelm_source").and_then(Value::as_str)?;
        if !page_actions::delivers(source, event) {
            return None;
        }
        let name = str_param(p, "seahelm_pane_id")?;
        let actions = {
            let mut st = self.lock();
            let pane = st.registry.resolve(Some(&name), "")?;
            st.page_actions.take_pane(&pane)
        };
        if actions.is_empty() {
            return None;
        }
        page_actions::hook_output(source, event, &page_actions::hook_context(&actions, &mut spill))
    }

    /// Every second: type actions whose hooks did not take them into panes
    /// whose agent is idle, and drop those of cards that went.
    pub fn spawn_page_flusher(self: &Arc<Self>) {
        let core = Arc::clone(self);
        let _ = std::thread::Builder::new().name("seahelm-core-pages".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            let at = now();
            let due: Vec<(String, Vec<PageAction>)> = {
                let mut st = core.lock();
                let live: std::collections::HashSet<String> = st.cards.list().iter().filter(|c| c.kind == CardKind::Page).map(|c| c.id.clone()).collect();
                st.page_actions.sweep(at, |id| live.contains(id));
                let panes: Vec<String> = st.page_actions.due_panes(at, TYPE_AFTER).into_iter().filter(|pane| ready_to_type(&st, pane)).collect();
                panes.into_iter().map(|pane| {
                    let a = st.page_actions.take_pane(&pane);
                    (pane, a)
                }).collect()
            };
            for (pane, actions) in due {
                if !actions.is_empty() {
                    type_into(&pane, &actions);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer::{Client, Verdict};
    use crate::rpc::Reply;

    const PANE: &str = "seahelm-repo-a";

    fn call(core: &Arc<Core>, method: &str, p: Value) -> RpcResult {
        match core.clone().call_checked(method, p, Some(1), || Verdict::Client { client: Client::MacApp, in_pane: None }) {
            Reply::Value(v) => v,
            Reply::Stream(_) => panic!("a stream"),
        }
    }

    fn hook(core: &Arc<Core>, event: &str, extra: Value) -> Value {
        let mut p = json!({"hook_event_name": event, "seahelm_pane_id": PANE, "seahelm_source": "claude-code", "session_id": "s1", "cwd": "/w/repo"});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            p[k] = v;
        }
        let Reply::Value(r) = core.clone().dispatch("hook", p, now()) else { panic!() };
        r.unwrap()
    }

    fn owned_by(p: Value) -> Value {
        let mut p = p;
        p[OWNER] = json!(PANE);
        p
    }

    fn running_pane_with_page() -> (tempfile::TempDir, Arc<Core>, String) {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::for_test(tmp.path());
        call(&core, "pane.register", json!({"pane": PANE, "worktree_path": "/w/repo"})).unwrap();
        hook(&core, "UserPromptSubmit", json!({"prompt": "compare the plans"}));
        let r = call(&core, "cards.page.show", owned_by(json!({"page_id": "plans", "title": "Two plans", "html": "<p>hi</p>", "options": ["A", "B"]}))).unwrap();
        let id = r["id"].as_str().unwrap().to_string();
        (tmp, core, id)
    }

    #[test]
    fn the_owner_is_the_callers_pane_never_what_it_says() {
        let mut p = json!({"page_id": "x", OWNER: "someone-else"});
        set_owner("cards.page.show", &mut p, || Some("mine".into()));
        assert_eq!(p[OWNER], "mine");
        set_owner("cards.page.show", &mut p, || None);
        assert!(p.get(OWNER).is_none());
        let mut other = json!({OWNER: "kept"});
        set_owner("cards.page", &mut other, || Some("mine".into()));
        assert_eq!(other[OWNER], "kept", "reads are not owned calls");
    }

    #[test]
    fn a_page_needs_a_pane_and_a_page_reads_back() {
        let (_tmp, core, id) = running_pane_with_page();
        assert!(call(&core, "cards.page.show", json!({"page_id": "plans", "html": "<p/>"})).is_err());
        assert!(call(&core, "cards.page.show", owned_by(json!({"page_id": "a b", "html": "<p/>"}))).is_err());
        let big = "x".repeat(MAX_HTML + 1);
        assert!(call(&core, "cards.page.show", owned_by(json!({"page_id": "big", "html": big}))).is_err());
        let page = call(&core, "cards.page", json!({"id": id})).unwrap();
        assert_eq!((page["html"].as_str(), page["title"].as_str(), page["pane_session_key"].as_str()), (Some("<p>hi</p>"), Some("Two plans"), Some(PANE)));
        let listed = call(&core, "cards.list", json!({})).unwrap();
        let card = listed["cards"].as_array().unwrap().iter().find(|c| c["kind"] == "page").cloned().unwrap();
        assert_eq!(card["page"]["page_id"], "plans");
    }

    #[test]
    fn mid_turn_actions_ride_the_next_tool_hook_then_the_stop() {
        let (_tmp, core, id) = running_pane_with_page();
        let r = call(&core, "cards.answer", json!({"id": id, "action": "pick", "data": {"plan": "B"}})).unwrap();
        assert_eq!(r["delivery"], "queued");
        let out = hook(&core, "PostToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}));
        let stdout: Value = serde_json::from_str(out["stdout"].as_str().unwrap()).unwrap();
        let context = stdout["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(context.contains(r#"[seahelm card plans #1] pick {"plan":"B"}"#), "{context}");
        // Delivered once.
        assert!(hook(&core, "PostToolUse", json!({"tool_name": "Bash"})).get("stdout").is_none());
        // A fallback button, at the turn's end: the Stop is blocked with it.
        call(&core, "cards.answer", json!({"id": id, "index": 1})).unwrap();
        let out = hook(&core, "Stop", json!({"last_assistant_message": "done"}));
        let stdout: Value = serde_json::from_str(out["stdout"].as_str().unwrap()).unwrap();
        assert_eq!(stdout["decision"], "block");
        assert!(stdout["reason"].as_str().unwrap().contains(r#"[seahelm card plans #2] option {"label":"B"}"#));
        // The blocked Stop did not end the turn: the agent goes on.
        assert_eq!(core.lock().registry.pane(PANE).unwrap().status, AgentStatus::Running);
        // The card is still up.
        assert!(call(&core, "cards.page", json!({"id": id})).is_ok());
        // A Stop with nothing to deliver ends the turn as ever.
        assert!(hook(&core, "Stop", json!({"last_assistant_message": "done"})).get("stdout").is_none());
        assert_ne!(core.lock().registry.pane(PANE).unwrap().status, AgentStatus::Running);
    }

    #[test]
    fn a_waiting_card_wait_takes_its_actions_before_any_hook() {
        let (_tmp, core, id) = running_pane_with_page();
        let waiter = {
            let core = Arc::clone(&core);
            std::thread::spawn(move || call(&core, "cards.page.wait", owned_by(json!({"page_id": "plans", "timeout_ms": 5000}))).unwrap())
        };
        // Let the wait begin before acting.
        let started = Instant::now();
        while !core.lock().page_actions.is_waited(&id) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        call(&core, "cards.answer", json!({"id": id, "action": "submit", "data": {"name": "x"}})).unwrap();
        let got = waiter.join().unwrap();
        assert_eq!(got["actions"][0]["action"], "submit");
        assert_eq!(got["actions"][0]["seq"], 1);
        assert!(hook(&core, "PostToolUse", json!({"tool_name": "Bash"})).get("stdout").is_none());
    }

    #[test]
    fn closing_a_page_ends_its_wait_and_drops_its_actions() {
        let (_tmp, core, id) = running_pane_with_page();
        call(&core, "cards.answer", json!({"id": id, "action": "pick"})).unwrap();
        call(&core, "cards.page.close", owned_by(json!({"page_id": "plans"}))).unwrap();
        assert!(hook(&core, "PostToolUse", json!({"tool_name": "Bash"})).get("stdout").is_none());
        assert!(call(&core, "cards.page", json!({"id": id})).is_err());
        assert!(call(&core, "cards.page.wait", owned_by(json!({"page_id": "plans", "timeout_ms": 10}))).is_err());
        let timed = {
            call(&core, "cards.page.show", owned_by(json!({"page_id": "p2", "html": "<p/>"}))).unwrap();
            call(&core, "cards.page.wait", owned_by(json!({"page_id": "p2", "timeout_ms": 10}))).unwrap()
        };
        assert_eq!(timed["timed_out"], true);
    }
}
