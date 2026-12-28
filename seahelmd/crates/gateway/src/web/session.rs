//! One seahelm-web connection: auth, then the fleet as the core reports it,
//! the page's requests, and the terminals it opened
//! (docs/seahelm-gateway-plan.md, "Web wire protocol").

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::{broadcast, mpsc, watch};

use super::frames::{self, VtEvent};
use super::vt::VtStreams;
use super::FIRST_MATE;
use crate::auth;
use crate::gateway::{Gateway, Kick};
use crate::rpc::{RpcError, RpcResult};
use crate::screen;

/// What the upgrade request said about the page.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub host: Option<String>,
    pub client_ip: String,
    pub user_agent: String,
    /// The TCP peer itself (loopback behind the tunnel), never a forwarded
    /// header: what the remote screen's connection rule goes by.
    pub peer_ip: Option<std::net::IpAddr>,
}

const PING_EVERY: Duration = Duration::from_secs(30);
/// Two and a half missed pongs.
const SILENCE_LIMIT: Duration = Duration::from_secs(75);
/// Refused on a share link: not about the shared pane.
const SHARE_FORBIDDEN: i64 = -32003;
/// How often a sign-in asks a silent core for the timeline, half a second
/// apart: a core the app is replacing answers within a couple of seconds.
const SNAPSHOT_TRIES: usize = 10;

/// Who is on the other end, once signed in.
enum Who {
    Nobody,
    Device { id: String, label: String },
    Share(Shared),
}

/// A share-link connection: the one pane it may see and act on.
struct Shared {
    key: String,
    link_id: String,
    /// The pane's client id (an alias), learnt from `pane.list`.
    pane_id: Option<String>,
    sender: String,
}

impl Shared {
    fn names(&self, r: &str) -> bool {
        !r.is_empty() && (r == self.key || self.pane_id.as_deref() == Some(r))
    }
}

struct Session {
    gw: Arc<Gateway>,
    meta: Meta,
    who: Who,
    vt_binary: bool,
    vt_deflate: bool,
    keys_binary: bool,
    vt: VtStreams,
    /// agent_type, model and effort last told per pane, so `pane.updated`
    /// goes out only when one changes (an agent starting, exiting to the
    /// shell, or switched to another model).
    sent_agent: HashMap<String, String>,
    /// Timeline rows at or below this were in the auth replay.
    message_floor: u64,
    out: mpsc::Sender<Message>,
    /// The remote screen this page has open, if any.
    screen: Option<screen::Watching>,
    /// Its receiver, handed to the select loop once opened.
    screen_opened: Option<watch::Receiver<screen::Shared>>,
    /// The last frame sent, and the last error told.
    screen_seq: u64,
    screen_error: Option<String>,
    /// H.264 only decodes from a key frame: set on open and whenever a frame
    /// was skipped, cleared by the next key frame.
    screen_need_key: bool,
    /// The displays and clipboard last told (`Shared`'s counters).
    screen_displays_seq: u64,
    screen_clipboard_seq: u64,
    /// This page's bitrate, following its link.
    screen_adapt: screen::Adapt,
    /// Files this page is sending in pieces, by upload id.
    uploads: HashMap<String, super::upload::Partial>,
    /// Recordings arriving as the user speaks (`voice.stream_*`), by id;
    /// shared with the passes that write them down.
    voice_streams: VoiceStreams,
}

type VoiceStreams = Arc<std::sync::Mutex<HashMap<String, crate::voice::stream::Stream>>>;

/// What the page knows a pane runs: its agent, and the model and effort
/// when the core has named them. Compared, so a change is told once.
fn agent_of(p: &Value) -> String {
    let s = |k: &str| p[k].as_str().unwrap_or("");
    format!("{}\u{1f}{}\u{1f}{}", s("agent_type"), s("model"), s("effort"))
}

pub async fn run(gw: Arc<Gateway>, socket: WebSocket, meta: Meta) {
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(256);
    let (vt_tx, mut vt_rx) = mpsc::channel::<VtEvent>(64);
    let mut events = gw.core.events();
    let mut messages = gw.core.messages();
    let mut cards = gw.core.cards();
    let mut first_mate = gw.core.first_mate();
    let mut kick = gw.kick.subscribe();
    let mut s = Session {
        gw: gw.clone(),
        meta,
        who: Who::Nobody,
        vt_binary: false,
        vt_deflate: false,
        keys_binary: false,
        vt: VtStreams::new(vt_tx),
        sent_agent: HashMap::new(),
        message_floor: 0,
        out: out_tx,
        screen: None,
        screen_opened: None,
        screen_seq: 0,
        screen_error: None,
        screen_need_key: true,
        screen_displays_seq: 0,
        screen_clipboard_seq: 0,
        screen_adapt: screen::Adapt::new(None, Instant::now()),
        uploads: HashMap::new(),
        voice_streams: Arc::default(),
    };
    let mut screen_rx: Option<watch::Receiver<screen::Shared>> = None;
    let mut ticker = tokio::time::interval(PING_EVERY);
    ticker.tick().await;
    let mut last_heard = Instant::now();
    adjust_clients(&gw, 1);

    loop {
        if let Some(rx) = s.screen_opened.take() {
            screen_rx = Some(rx);
        }
        if s.screen.is_none() {
            screen_rx = None;
        }
        let authed = !matches!(s.who, Who::Nobody);
        let outbound: Vec<Message> = tokio::select! {
            incoming = stream.next() => {
                last_heard = Instant::now();
                match incoming {
                    Some(Ok(Message::Text(text))) => s.handle_text(text.as_str()).await,
                    Some(Ok(Message::Binary(bytes))) => { s.handle_binary(&bytes); Vec::new() }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => Vec::new(),
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                }
            }
            Some(m) = out_rx.recv() => vec![m],
            Some(e) = vt_rx.recv() => {
                if authed && s.vt.is_current(&e) { vec![s.encode_vt(&e)] } else { Vec::new() }
            }
            ev = events.recv() => match ev {
                Ok(ev) if authed => s.core_event(&ev),
                Ok(_) => Vec::new(),
                // Missed events: the page's picture is stale. A reconnect
                // rebuilds it from scratch.
                Err(broadcast::error::RecvError::Lagged(_)) if authed => break,
                Err(broadcast::error::RecvError::Lagged(_)) => Vec::new(),
                Err(broadcast::error::RecvError::Closed) => break,
            },
            row = messages.recv() => match row {
                Ok(row) if authed => s.message(&row),
                Ok(_) => Vec::new(),
                Err(broadcast::error::RecvError::Lagged(_)) if authed => break,
                Err(broadcast::error::RecvError::Lagged(_)) => Vec::new(),
                Err(broadcast::error::RecvError::Closed) => break,
            },
            changed = cards.changed() => {
                if changed.is_err() { break; }
                let list = cards.borrow_and_update().clone();
                if authed { vec![s.cards_notify(&list)] } else { Vec::new() }
            }
            changed = first_mate.changed() => {
                if changed.is_err() { break; }
                let state = first_mate.borrow_and_update().clone();
                match (authed, &s.who, state) {
                    (true, Who::Device { .. }, Some(st)) => vec![notify("autopilot.state", (*st).clone())],
                    _ => Vec::new(),
                }
            }
            changed = screen_changed(&mut screen_rx) => match (changed, screen_rx.as_mut()) {
                (true, Some(rx)) => s.screen_update(rx),
                _ => s.screen_closed("gateway"),
            },
            k = kick.recv() => match k {
                Ok(k) if s.kicked(&k) => break,
                _ => Vec::new(),
            },
            _ = ticker.tick() => {
                if last_heard.elapsed() > SILENCE_LIMIT { break; }
                s.vt.reap();
                if s.share_dead() { break; }
                vec![Message::Ping(Vec::new().into())]
            }
        };
        let mut failed = false;
        for m in outbound {
            if sink.send(m).await.is_err() {
                failed = true;
                break;
            }
        }
        if failed {
            break;
        }
    }
    s.vt.close_all();
    if let Who::Device { id, .. } = &s.who {
        let mut c = gw.connected_devices.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = c.get_mut(id) {
            *n = n.saturating_sub(1);
        }
    }
    adjust_clients(&gw, -1);
    let _ = sink.close().await;
}

/// The next change to the open screen; never, while none is open.
async fn screen_changed(rx: &mut Option<watch::Receiver<screen::Shared>>) -> bool {
    match rx {
        Some(r) => r.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

fn adjust_clients(gw: &Gateway, by: isize) {
    let mut st = gw.web_status.lock().unwrap_or_else(|e| e.into_inner());
    st.clients = st.clients.saturating_add_signed(by);
}

fn notify(method: &str, params: Value) -> Message {
    text(&json!({"type": "notify", "method": method, "params": params}))
}

fn text(v: &Value) -> Message {
    Message::Text(v.to_string().into())
}

fn response(id: &Value, result: RpcResult) -> Message {
    match result {
        Ok(v) => text(&json!({"id": id, "result": v})),
        Err(e) => text(&json!({"id": id, "error": {"code": e.code, "message": e.message}})),
    }
}

fn str_of<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// What a request names a pane by.
fn pane_ref(p: &Value) -> Option<String> {
    str_of(p, "pane_session_key").or_else(|| str_of(p, "pane_id")).map(str::to_string)
}

/// Input on a screen that is not open.
const SCREEN_CLOSED: i64 = -32010;

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A recording not transcribed; the message says why, to show as is.
const VOICE_REFUSED: i64 = -32070;

fn u32_of(p: &Value, k: &str) -> Option<u32> {
    p.get(k).and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32)
}

fn ask_of(p: &Value) -> screen::Ask {
    screen::Ask {
        fps: u32_of(p, "fps"),
        max_short: u32_of(p, "max_short"),
        kbps: u32_of(p, "kbps"),
        codecs: p.get("codecs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
    }
}

/// A page's screen input, checked, as the app reads it.
fn screen_input(method: &str, p: &Value) -> Result<Value, RpcError> {
    let unit = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| (0.0..=1.0).contains(v));
    let bad = |m: &str| Err(RpcError::invalid_params(m));
    match method {
        "screen.pointer" => {
            let action = str_of(p, "action").unwrap_or("");
            if !["move", "down", "up", "click", "double", "right"].contains(&action) {
                return bad("action: move, down, up, click, double or right");
            }
            let (Some(x), Some(y)) = (unit("x"), unit("y")) else { return bad("x and y between 0 and 1") };
            Ok(json!({"type": "pointer", "action": action, "x": x, "y": y}))
        }
        "screen.scroll" => {
            let d = |k: &str| p.get(k).and_then(Value::as_f64).unwrap_or(0.0).clamp(-5000.0, 5000.0);
            let (Some(x), Some(y)) = (unit("x"), unit("y")) else { return bad("x and y between 0 and 1") };
            Ok(json!({"type": "scroll", "x": x, "y": y, "dx": d("dx"), "dy": d("dy")}))
        }
        "screen.key" => match str_of(p, "key").filter(|k| k.len() <= 64) {
            Some(k) => Ok(json!({"type": "key", "key": k})),
            None => bad("key required"),
        },
        "screen.clipboard" => match str_of(p, "text").filter(|t| t.len() <= screen::MAX_CLIPBOARD) {
            Some(t) => Ok(json!({"type": "clipboard", "text": t})),
            None => bad("text required, at most 256 KB"),
        },
        _ => match str_of(p, "text").filter(|t| t.chars().count() <= 4000) {
            Some(t) => Ok(json!({"type": "text", "text": t})),
            None => bad("text required, at most 4000 characters"),
        },
    }
}

/// Methods a paired page may not call: the core's client-side plumbing.
const NOT_FOR_PAGES: &[&str] = &[
    "pane.register", "pane.unregister", "pane.sync", "worktrees.set", "layouts.set", "client.visible", "events.subscribe",
    "message.subscribe", "hook", "suggest", "cards.raise", "cards.clear", "autopilot.propose", "agent.forget",
    // An agent's own verbs for the pages it shows.
    "cards.page.show", "cards.page.update", "cards.page.close", "cards.page.wait",
];

impl Session {
    fn via(&self) -> String {
        match &self.who {
            Who::Device { label, .. } => format!("web:{label}"),
            Who::Share(s) => format!("share:{}", s.sender),
            Who::Nobody => "web".into(),
        }
    }

    /// A core call carrying who it is for.
    async fn core(&self, method: &str, mut params: Value) -> RpcResult {
        if let Some(o) = params.as_object_mut() {
            o.insert("_meta".into(), json!({"via": self.via()}));
        }
        self.gw.core.call(method, params).await
    }

    fn shared(&self) -> Option<&Shared> {
        match &self.who {
            Who::Share(s) => Some(s),
            _ => None,
        }
    }

    /// True for a paired page; for a share page only when a ref names its pane.
    fn in_scope(&self, refs: &[Option<&str>]) -> bool {
        match self.shared() {
            None => true,
            Some(s) => refs.iter().flatten().any(|r| s.names(r)),
        }
    }

    fn kicked(&self, k: &Kick) -> bool {
        match (k, &self.who) {
            (Kick::All, Who::Nobody) => false,
            (Kick::All, _) => true,
            (Kick::Device(d), Who::Device { id, .. }) => d == id,
            (Kick::Share(l), Who::Share(s)) => *l == s.link_id,
            _ => false,
        }
    }

    /// A share page whose link was revoked or ran out.
    fn share_dead(&self) -> bool {
        let Some(s) = self.shared() else { return false };
        let st = self.gw.store();
        !st.state.share_links.iter().any(|l| l.id == s.link_id && l.is_live(auth::now()))
    }

    fn encode_vt(&self, e: &VtEvent) -> Message {
        if self.vt_binary {
            if let Some(f) = frames::encode_vt(e, self.vt_deflate) {
                return Message::Binary(f.into());
            }
        }
        text(&frames::legacy_notify(e))
    }

    fn handle_binary(&mut self, bytes: &[u8]) {
        if matches!(self.who, Who::Nobody) || !self.keys_binary {
            return;
        }
        if let Some((key, utf8)) = frames::decode_keys(bytes) {
            if self.vt.is_open(&key) {
                self.vt.send(&key, utf8);
            }
        }
    }

    async fn handle_text(&mut self, raw: &str) -> Vec<Message> {
        let Ok(req) = serde_json::from_str::<Value>(raw) else {
            return vec![response(&json!(""), Err(RpcError::new(-32700, "parse error")))];
        };
        let Some(method) = req.get("method").and_then(Value::as_str).map(str::to_string) else {
            return vec![response(&json!(""), Err(RpcError::new(-32700, "parse error")))];
        };
        let id = match req.get("id") {
            Some(Value::String(s)) => json!(s),
            Some(Value::Null) | None => json!(""),
            Some(other) => json!(other.to_string()),
        };
        let params = req.get("params").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        if matches!(self.who, Who::Nobody) {
            if method != "auth" {
                return vec![response(&id, Err(RpcError::new(-32001, "unauthorized")))];
            }
            return self.auth(&id, &params).await;
        }
        if let Some(refused) = self.share_gate(&method, &params) {
            return vec![response(&id, Err(refused))];
        }
        match self.request(&id, &method, params).await {
            Some(r) => vec![response(&id, r)],
            None => Vec::new(),
        }
    }

    /// A share page's request that may not go through.
    fn share_gate(&self, method: &str, p: &Value) -> Option<RpcError> {
        let s = self.shared()?;
        let refuse = || Some(RpcError::new(SHARE_FORBIDDEN, "not allowed on a shared pane"));
        match method {
            "ping" | "session.snapshot" | "pane.list" | "fleet.groups" => None,
            // A guest may already type into the pane; a file it attaches only
            // lands on this machine for the message that names it.
            "file.upload" | "file.upload_part" => None,
            "cards.answer" | "cards.dismiss" | "cards.page" => {
                let id = str_of(p, "id")?;
                let cards = self.gw.core.cards().borrow().clone();
                let mine = cards.iter().any(|c| c["id"].as_str() == Some(id) && c["pane_session_key"].as_str().is_some_and(|k| s.names(k)));
                if mine {
                    None
                } else {
                    refuse()
                }
            }
            // A guest does not get to reshape the owner's terminal.
            "pane.vt_size" => refuse(),
            "pane.vt_open" | "pane.vt_close" | "pane.vt_keepalive" | "pane.send_keys" | "pane.send_text" | "pane.seen" | "message.history" | "agent.commands" => {
                let refs: Vec<&str> = ["pane_session_key", "pane_id"].iter().filter_map(|k| str_of(p, k)).collect();
                if !refs.is_empty() && refs.iter().all(|r| s.names(r)) {
                    None
                } else {
                    refuse()
                }
            }
            _ => refuse(),
        }
    }

    /// One request after auth. None: answered later by a spawned task.
    async fn request(&mut self, id: &Value, method: &str, mut p: Value) -> Option<RpcResult> {
        Some(match method {
            "ping" => Ok(json!({"pong": true})),
            "session.snapshot" | "pane.list" => self.panes().await.map(|panes| json!({"panes": panes})),
            "fleet.groups" => {
                let mode = str_of(&p, "mode").unwrap_or("repository").to_string();
                let (wts, panes) = tokio::join!(self.gw.core.call("worktree.list", json!({})), self.gw.core.call("pane.list", json!({})));
                let wts = wts.map(|r| r["worktrees"].as_array().cloned().unwrap_or_default());
                let panes = panes.map(|r| r["panes"].as_array().cloned().unwrap_or_default());
                match (wts, panes) {
                    (Ok(mut wts), Ok(panes)) => {
                        if let Some(s) = self.shared() {
                            let mine: Vec<&str> =
                                panes.iter().filter(|p| p["pane_session_key"].as_str().is_some_and(|k| s.names(k))).filter_map(|p| p["worktree_path"].as_str()).collect();
                            wts.retain(|w| w["worktree_path"].as_str().is_some_and(|w| mine.contains(&w)));
                        }
                        Ok(super::fleet::groups(&mode, &wts, &panes, auth::now()))
                    }
                    (Err(e), _) | (_, Err(e)) => Err(e),
                }
            }
            "pane.vt_open" => {
                let key = pane_ref(&p).unwrap_or_default();
                let vt = &mut self.vt;
                let mut r = tokio::task::block_in_place(|| vt.open(&key));
                // A listed pane no window has shown yet has no session: the
                // core starts its shell, and the page attaches to that.
                if r["ok"] != true && !key.is_empty() {
                    let started = self.core("pane.start_session", json!({"pane_session_key": key})).await;
                    if started.is_ok_and(|s| s["started"] == true) {
                        let vt = &mut self.vt;
                        r = tokio::task::block_in_place(|| vt.open(&key));
                    }
                }
                Ok(r)
            }
            "pane.vt_size" => {
                let key = pane_ref(&p).unwrap_or_default();
                let n = |k: &str| p.get(k).and_then(Value::as_u64).unwrap_or(0).min(u16::MAX as u64) as u16;
                let (cols, rows) = (n("cols"), n("rows"));
                let take_over = p.get("take_over").and_then(Value::as_bool).unwrap_or(false);
                let vt = &mut self.vt;
                Ok(tokio::task::block_in_place(|| vt.resize(&key, cols, rows, take_over)))
            }
            "pane.vt_close" => {
                self.vt.close(&pane_ref(&p).unwrap_or_default());
                Ok(json!({"ok": true}))
            }
            "pane.vt_keepalive" => {
                self.vt.keepalive(&pane_ref(&p).unwrap_or_default());
                Ok(json!({"ok": true}))
            }
            "pane.send_keys" => {
                let key = pane_ref(&p).unwrap_or_default();
                let bytes = str_of(&p, "b64")
                    .and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok())
                    .or_else(|| p.get("text").and_then(Value::as_str).map(|t| t.as_bytes().to_vec()));
                match bytes {
                    Some(bytes) if self.vt.is_open(&key) => Ok(json!({"sent": self.vt.send(&key, bytes)})),
                    _ => {
                        p["pane_id"] = json!(key);
                        self.core("pane.send_keys", p).await
                    }
                }
            }
            "pane.send_text" => {
                if let Some(k) = pane_ref(&p) {
                    p["pane_id"] = json!(k);
                }
                // A message from a share link carries who said it; keystrokes cannot.
                if let Some(s) = self.shared() {
                    if p["enter"].as_bool() == Some(true) {
                        let said = str_of(&p, "text").or_else(|| str_of(&p, "command")).map(str::to_string);
                        if let Some(t) = said {
                            p["text"] = json!(format!("[from {}] {t}", s.sender));
                            if let Some(o) = p.as_object_mut() {
                                o.remove("command");
                            }
                        }
                    }
                }
                self.core("pane.send_text", p).await
            }
            // Seconds of git, disk reads, or a session to start: answered off
            // the select loop so pings and broadcast streams never stall.
            "worktree.create"
            | "pane.new"
            | "worktree.delete"
            | "fs.preview.read"
            | "fs.read"
            | "fs.list"
            | "fs.dir"
            | "git.diff"
            | "git.changes"
            | "git.stats" => {
                let gw = self.gw.clone();
                let out = self.out.clone();
                let id = id.clone();
                let method = method.to_string();
                if let Some(o) = p.as_object_mut() {
                    o.insert("_meta".into(), json!({"via": self.via()}));
                }
                tokio::spawn(async move {
                    let r = gw.core.call(&method, p).await;
                    let _ = out.send(response(&id, r)).await;
                });
                return None;
            }
            // A pasted screenshot or a picked file, kept on this machine so the
            // pane's agent can open it; the page puts the path in the message.
            // Share pages may too: their guest types into the pane anyway.
            "file.upload" => {
                let name = str_of(&p, "name").unwrap_or("file").to_string();
                let Some(bytes) = str_of(&p, "b64").and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok()) else {
                    return Some(Err(RpcError::invalid_params("b64 required")));
                };
                if bytes.len() > super::upload::MAX_BYTES {
                    return Some(Err(RpcError::invalid_params(format!("larger than {} MB", super::upload::MAX_BYTES >> 20))));
                }
                let root = super::upload::root();
                match tokio::task::spawn_blocking(move || super::upload::save(&root, &name, &bytes)).await {
                    Ok(Ok(path)) => Ok(json!({"path": path.to_string_lossy()})),
                    Ok(Err(e)) => Err(RpcError::internal(e.to_string())),
                    Err(e) => Err(RpcError::internal(e.to_string())),
                }
            }
            // A file too large for one message (a phone's video), in pieces
            // of at most MAX_BYTES, in order: the first (`offset` 0, with
            // `name` and `total`) answers an `upload` id the rest name; the
            // last answers the file's `path`, as `file.upload` does. The
            // pieces of an upload cut off by a dropped socket are swept with
            // the other drops.
            "file.upload_part" => {
                let Some(bytes) = str_of(&p, "b64").and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok()) else {
                    return Some(Err(RpcError::invalid_params("b64 required")));
                };
                if bytes.len() > super::upload::MAX_BYTES {
                    return Some(Err(RpcError::invalid_params(format!("a piece is at most {} MB", super::upload::MAX_BYTES >> 20))));
                }
                let offset = p.get("offset").and_then(Value::as_u64).unwrap_or(0);
                let (id, mut part) = match str_of(&p, "upload") {
                    Some(id) => match self.uploads.remove(id) {
                        Some(part) => (id.to_string(), part),
                        None => return Some(Err(RpcError::invalid_params("no such upload"))),
                    },
                    None => {
                        let name = str_of(&p, "name").unwrap_or("file").to_string();
                        let total = p.get("total").and_then(Value::as_u64).unwrap_or(0);
                        let root = super::upload::root();
                        match tokio::task::spawn_blocking(move || super::upload::begin(&root, &name, total)).await {
                            Ok(Ok(part)) => (format!("{:016x}", rand::random::<u64>()), part),
                            Ok(Err(e)) => return Some(Err(RpcError::invalid_params(e))),
                            Err(e) => return Some(Err(RpcError::internal(e.to_string()))),
                        }
                    }
                };
                let wrote = tokio::task::spawn_blocking(move || super::upload::append(&mut part, offset, &bytes).map(|done| (done, part))).await;
                match wrote {
                    Ok(Ok((true, part))) => Ok(json!({"path": part.path.to_string_lossy()})),
                    Ok(Ok((false, part))) => {
                        let received = part.written;
                        self.uploads.insert(id.clone(), part);
                        Ok(json!({"upload": id, "received": received}))
                    }
                    Ok(Err(e)) => Err(RpcError::invalid_params(e)),
                    Err(e) => Err(RpcError::internal(e.to_string())),
                }
            }
            // The page's microphone: a recording it decoded to 16 kHz WAV,
            // answered with the words once whisper is done with them (a
            // second or two), the socket free meanwhile. Not for share pages.
            "voice.transcribe" => {
                let Some(bytes) = str_of(&p, "b64").and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok()) else {
                    return Some(Err(RpcError::invalid_params("b64 required")));
                };
                let gw = self.gw.clone();
                let out = self.out.clone();
                let id = id.clone();
                let pane = pane_ref(&p);
                tokio::spawn(async move {
                    let r = gw.voice.transcribe(&gw, crate::voice::Audio::Wav(bytes), pane.as_deref()).await;
                    let r = r.map(|text| json!({"text": text})).map_err(|e| RpcError::new(VOICE_REFUSED, e));
                    let _ = out.send(response(&id, r)).await;
                });
                return None;
            }
            // The microphone as the user speaks: open a stream (answered
            // once the model is on its way into memory), send 16 kHz 16-bit
            // PCM every half second (`voice.partial` notifications bring the
            // words so far), close it for the words that stay — or cancel.
            "voice.stream_open" => {
                let (gw, out, id, streams) = (self.gw.clone(), self.out.clone(), id.clone(), self.voice_streams.clone());
                let pane = pane_ref(&p);
                tokio::spawn(async move {
                    let r = match gw.voice.open_stream(&gw, pane.as_deref()).await {
                        Ok(stream) => {
                            let key = format!("{:016x}", rand::random::<u64>());
                            lock(&streams).insert(key.clone(), stream);
                            Ok(json!({"stream": key}))
                        }
                        Err(e) => Err(RpcError::new(VOICE_REFUSED, e)),
                    };
                    let _ = out.send(response(&id, r)).await;
                });
                return None;
            }
            "voice.stream_append" => {
                let key = str_of(&p, "stream").unwrap_or_default().to_string();
                let Some(bytes) = str_of(&p, "b64").and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok()) else {
                    return Some(Err(RpcError::invalid_params("b64 required")));
                };
                let job = {
                    let mut streams = lock(&self.voice_streams);
                    let Some(stream) = streams.get_mut(&key) else {
                        return Some(Err(RpcError::invalid_params("no such stream")));
                    };
                    if let Err(e) = stream.append_pcm16(&bytes) {
                        return Some(Err(RpcError::new(VOICE_REFUSED, e)));
                    }
                    stream.next_partial().map(|job| (job, stream.model.clone(), stream.prompt.clone()))
                };
                if let Some((job, model, prompt)) = job {
                    let (gw, out, streams) = (self.gw.clone(), self.out.clone(), self.voice_streams.clone());
                    tokio::spawn(async move {
                        let heard = gw.voice.partial(model, &job, prompt).await;
                        let open = match lock(&streams).get_mut(&key) {
                            Some(stream) => {
                                stream.partial_done(&job, heard.as_ref().and_then(|(_, l)| l.clone()));
                                true
                            }
                            None => false,
                        };
                        if let Some((text, _)) = heard.filter(|(t, _)| open && !t.is_empty()) {
                            let _ = out.send(notify("voice.partial", json!({"stream": key, "seq": job.seq, "text": text, "clipped": job.clipped}))).await;
                        }
                    });
                }
                Ok(json!({"ok": true}))
            }
            "voice.stream_close" => {
                let key = str_of(&p, "stream").unwrap_or_default();
                let Some(mut stream) = lock(&self.voice_streams).remove(key) else {
                    return Some(Err(RpcError::invalid_params("no such stream")));
                };
                if p["cancel"].as_bool() == Some(true) {
                    return Some(Ok(json!({"ok": true})));
                }
                let (gw, out, id) = (self.gw.clone(), self.out.clone(), id.clone());
                tokio::spawn(async move {
                    let r = gw.voice.finish(&mut stream).await.map(|text| json!({"text": text})).map_err(|e| RpcError::new(VOICE_REFUSED, e));
                    let _ = out.send(response(&id, r)).await;
                });
                return None;
            }
            "screen.open" => Ok(self.screen_open(&p)),
            "screen.quality" => {
                if let Some(w) = &self.screen {
                    let mut ask = ask_of(&p);
                    if let Some(k) = ask.kbps {
                        self.screen_adapt.ask(k, Instant::now());
                        ask.kbps = Some(self.screen_adapt.kbps());
                    }
                    self.gw.screen.set_quality(w.id, &ask);
                }
                Ok(json!({"ok": self.screen.is_some()}))
            }
            // The page's decoder broke: nothing more until a key frame.
            "screen.key_frame" => {
                if self.screen.is_some() {
                    self.screen_need_key = true;
                    self.gw.screen.request_key_frame();
                }
                Ok(json!({"ok": self.screen.is_some()}))
            }
            // Capture another display (one `screen.info` listed); null: the main one.
            "screen.display" => {
                if self.screen.is_none() {
                    return Some(Err(RpcError::new(SCREEN_CLOSED, "the screen is not open")));
                }
                self.gw.screen.choose_display(p.get("id").and_then(Value::as_u64));
                Ok(json!({"ok": true}))
            }
            "screen.close" => {
                if self.screen.take().is_some() {
                    eprintln!("seahelm-gateway: screen: {} closed it", self.via());
                }
                Ok(json!({"ok": true}))
            }
            "screen.pointer" | "screen.scroll" | "screen.key" | "screen.text" | "screen.clipboard" => match screen_input(method, &p) {
                Err(e) => Err(e),
                Ok(_) if self.screen.is_none() => Err(RpcError::new(SCREEN_CLOSED, "the screen is not open")),
                Ok(msg) => Ok(json!({"sent": self.gw.screen.input(msg)})),
            },
            m if NOT_FOR_PAGES.contains(&m) => Err(RpcError::not_found(m)),
            m => self.core(m, p).await,
        })
    }

    /// `pane.list` as this page may see it: First Mate's pane left out (it
    /// comes with `autopilot.state`), a share page held to its pane.
    async fn panes(&mut self) -> Result<Vec<Value>, RpcError> {
        let r = self.gw.core.call("pane.list", json!({})).await?;
        let mut panes: Vec<Value> = r["panes"].as_array().cloned().unwrap_or_default();
        panes.retain(|p| p["pane_session_key"].as_str() != Some(FIRST_MATE));
        if let Who::Share(s) = &mut self.who {
            panes.retain(|p| p["pane_session_key"].as_str() == Some(s.key.as_str()));
            if let Some(alias) = panes.first().and_then(|p| p["pane_id"].as_str()) {
                s.pane_id = Some(alias.to_string());
            }
        }
        self.sent_agent = panes
            .iter()
            .filter_map(|p| Some((p["pane_session_key"].as_str()?.to_string(), agent_of(p))))
            .collect();
        Ok(panes)
    }

    // MARK: remote screen

    /// `screen.open`: `{ok: true}`, or `{ok: false, reason, message}`.
    fn screen_open(&mut self, p: &Value) -> Value {
        let refuse = |reason: &str, message: &str| json!({"ok": false, "reason": reason, "message": message});
        let Who::Device { id, label } = &self.who else {
            return refuse("forbidden", "Only a paired device can open the screen.");
        };
        let (enabled, via) = {
            let st = self.gw.store();
            (st.config.web.screen_control, st.state.devices.iter().find(|d| &d.id == id).map(|d| d.via.clone()))
        };
        if !enabled {
            return refuse("disabled", "Screen control is off. Turn it on in seahelm's Settings ▸ Pairing on the Mac.");
        }
        if via.as_deref() == Some("telegram") {
            return refuse("telegram", "Screen control is not available in Telegram. Open seahelm in the browser instead.");
        }
        if !self.meta.peer_ip.is_some_and(screen::peer_allowed) {
            return refuse("insecure", "This connection is not encrypted. Open seahelm over HTTPS (your tunnel or tailscale serve) or a Tailscale address.");
        }
        let label = label.clone();
        self.screen = None;
        match self.gw.screen.open(&label, &ask_of(p)) {
            Ok((w, rx)) => {
                eprintln!("seahelm-gateway: screen: opened by {} from {}", self.via(), self.meta.client_ip);
                self.screen = Some(w);
                self.screen_opened = Some(rx);
                self.screen_seq = 0;
                self.screen_error = None;
                self.screen_need_key = true;
                self.screen_displays_seq = 0;
                self.screen_clipboard_seq = 0;
                self.screen_adapt = screen::Adapt::new(u32_of(p, "kbps"), Instant::now());
                json!({"ok": true, "codecs": ["h264", "jpeg"]})
            }
            Err(m) => refuse("unavailable", m),
        }
    }

    fn screen_closed(&mut self, reason: &str) -> Vec<Message> {
        self.screen = None;
        vec![notify("screen.state", json!({"open": false, "reason": reason}))]
    }

    /// What the page needs to hear about a change to the screen it watches.
    fn screen_update(&mut self, rx: &mut watch::Receiver<screen::Shared>) -> Vec<Message> {
        let st = rx.borrow_and_update().clone();
        let Some(w) = &self.screen else { return Vec::new() };
        if st.epoch != w.epoch {
            return self.screen_closed("stopped");
        }
        if !st.provider {
            return self.screen_closed("app_gone");
        }
        let mut out = Vec::new();
        if st.error != self.screen_error {
            self.screen_error = st.error.clone();
            out.push(notify("screen.state", json!({"open": true, "error": st.error})));
        }
        if st.displays_seq != self.screen_displays_seq {
            self.screen_displays_seq = st.displays_seq;
            if let Some(d) = &st.displays {
                out.push(notify("screen.info", json!({"displays": d["list"], "display": d["current"]})));
            }
        }
        if st.clipboard_seq != self.screen_clipboard_seq {
            self.screen_clipboard_seq = st.clipboard_seq;
            if let Some(t) = &st.clipboard {
                out.push(notify("screen.info", json!({"clipboard": t.as_str()})));
            }
        }
        if let Some(f) = st.frame.filter(|_| st.seq != self.screen_seq) {
            // The first frame after open follows seq 0 by more than one
            // without anything having been lost.
            let skipped = self.screen_seq != 0 && st.seq != self.screen_seq + 1;
            self.screen_seq = st.seq;
            let now = Instant::now();
            // Only H.264 has a bitrate to follow the link with.
            let retuned = match (f.codec == screen::CODEC_H264, skipped) {
                (false, _) => None,
                (true, true) => self.screen_adapt.skipped(now),
                (true, false) => self.screen_adapt.delivered(now),
            };
            if let (Some(kbps), Some(w)) = (retuned, &self.screen) {
                self.gw.screen.set_quality(w.id, &screen::Ask { kbps: Some(kbps), ..Default::default() });
                out.push(notify("screen.info", json!({"kbps": kbps})));
            }
            if f.codec == screen::CODEC_H264 && !f.key && (self.screen_need_key || skipped) {
                self.screen_need_key = true;
                self.gw.screen.request_key_frame();
                return out;
            }
            if f.key {
                self.screen_need_key = false;
            }
            out.push(Message::Binary(screen::encode_for_page(&f).into()));
        }
        out
    }

    fn cards_notify(&self, list: &[Value]) -> Message {
        let cards: Vec<&Value> = list.iter().filter(|c| self.in_scope(&[c["pane_session_key"].as_str(), c["pane_id"].as_str()])).collect();
        notify("cards", json!({"cards": cards}))
    }

    fn message(&self, row: &Value) -> Vec<Message> {
        if row["seq"].as_u64().is_some_and(|s| s <= self.message_floor) {
            return Vec::new();
        }
        if !self.in_scope(&[row["pane_session_key"].as_str(), row["pane_id"].as_str()]) {
            return Vec::new();
        }
        vec![notify("pane.message", row.clone())]
    }

    /// A core event, in the page's words.
    fn core_event(&mut self, ev: &Value) -> Vec<Message> {
        let ty = ev["type"].as_str().unwrap_or("");
        let key = ev["pane_session_key"].as_str().unwrap_or("");
        if key == FIRST_MATE || !self.in_scope(&[Some(key), ev["pane_id"].as_str()]) {
            return Vec::new();
        }
        let pick = |keys: &[&str]| {
            let mut m = Map::new();
            for k in keys {
                if let Some(v) = ev.get(*k) {
                    m.insert((*k).into(), v.clone());
                }
            }
            Value::Object(m)
        };
        const STATUS_KEYS: &[&str] = &["pane_id", "pane_session_key", "status", "old_status", "agent_type", "model", "effort", "worktree_path", "last_message"];
        match ty {
            "pane.status_changed" => {
                if ev["agent_type"].is_string() {
                    self.sent_agent.insert(key.into(), agent_of(ev));
                }
                vec![notify("pane.status", pick(STATUS_KEYS))]
            }
            "pane.updated" => {
                if !ev["agent_type"].is_string() { return Vec::new() }
                let a = agent_of(ev);
                if self.sent_agent.get(key) == Some(&a) {
                    return Vec::new();
                }
                self.sent_agent.insert(key.into(), a);
                vec![notify("pane.status", pick(STATUS_KEYS))]
            }
            "pane.renamed" => vec![notify("pane.status", pick(&["pane_id", "pane_session_key", "worktree_path", "custom_title", "display_title"]))],
            "pane.unseen_changed" => vec![notify("pane.status", pick(&["pane_id", "pane_session_key", "worktree_path", "unseen"]))],
            "pane.closed" => {
                self.sent_agent.remove(key);
                vec![notify("pane.closed", pick(&["pane_id", "pane_session_key", "worktree_path"]))]
            }
            "pane.registered" => {
                let pane = ev.get("pane").cloned().unwrap_or_else(|| ev.clone());
                if pane["agent_type"].is_string() {
                    self.sent_agent.insert(key.into(), agent_of(&pane));
                }
                vec![notify("pane.added", pane)]
            }
            _ => Vec::new(),
        }
    }

    // MARK: auth

    async fn auth(&mut self, id: &Value, p: &Value) -> Vec<Message> {
        let s = |k: &str| str_of(p, k).unwrap_or("").to_string();
        let (token, mac, code, init_data, share) = (s("token"), s("mac_id"), s("code"), s("telegram_init_data"), s("share"));
        let telegram_only = {
            let st = self.gw.store();
            match (st.telegram_host(), self.meta.host.as_deref()) {
                (Some(want), Some(host)) => want == host,
                _ => false,
            }
        };

        let outcome: Result<(Who, Option<String>), &'static str> = if !share.is_empty() {
            let pane = s("pane");
            let check = auth::check_share(&self.gw.store().state.share_links, &share, &pane, auth::now());
            match check {
                auth::ShareCheck::Valid { id: link_id, recipient } => match recipient.or_else(|| auth::sender_name(&s("name"))) {
                    Some(sender) => Ok((Who::Share(Shared { key: pane, link_id, pane_id: None, sender }), None)),
                    None => Err("name_required"),
                },
                auth::ShareCheck::Expired => Err("expired"),
                auth::ShareCheck::Invalid => Err("invalid"),
            }
        } else if !token.is_empty() {
            self.sign_in_with_token(&mac, &token)
        } else if !init_data.is_empty() {
            let (token, cfg) = {
                let st = self.gw.store();
                (st.bot_token(), st.config.telegram.clone())
            };
            match auth::telegram_sign_in(&init_data, token.as_deref(), &cfg) {
                Some(user) => {
                    eprintln!("seahelm-gateway: Telegram sign-in accepted for {}", user.id);
                    let label = user.username.map(|u| format!("Telegram @{u}")).unwrap_or_else(|| format!("Telegram {}", user.id));
                    Ok(self.new_device(&label, "telegram"))
                }
                None => {
                    eprintln!("seahelm-gateway: Telegram sign-in refused");
                    Err("invalid")
                }
            }
        } else if !code.is_empty() {
            if telegram_only {
                eprintln!("seahelm-gateway: pairing code refused on the Telegram host");
                Err("invalid")
            } else {
                let ip = self.meta.client_ip.clone();
                if !self.gw.limiter.lock().unwrap_or_else(|e| e.into_inner()).allow(&ip) {
                    return vec![response(id, Err(RpcError::new(-32029, "rate_limited")))];
                }
                let ok = auth::verify_code(self.gw.store().secrets.pair_code.as_deref(), &code);
                let mut limiter = self.gw.limiter.lock().unwrap_or_else(|e| e.into_inner());
                if ok {
                    limiter.success(&ip);
                    drop(limiter);
                    let label = device_label(&self.meta.user_agent);
                    Ok(self.new_device(&label, "code"))
                } else {
                    limiter.failure(&ip);
                    Err("invalid")
                }
            }
        } else {
            Err("invalid")
        };

        let (who, token) = match outcome {
            Ok(x) => x,
            Err(reason) => {
                let reply = json!({"ok": false, "reason": reason, "vt_binary": false, "vt_deflate": false, "keys_binary": false});
                return vec![response(id, Ok(reply))];
            }
        };
        if let Who::Device { id: dev, .. } = &who {
            *self.gw.connected_devices.lock().unwrap_or_else(|e| e.into_inner()).entry(dev.clone()).or_default() += 1;
        }
        self.who = who;
        self.vt_binary = p["vt_binary"].as_bool().unwrap_or(false);
        self.vt_deflate = self.vt_binary && p["vt_deflate"].as_bool().unwrap_or(false);
        self.keys_binary = p["keys_binary"].as_bool().unwrap_or(false);

        let mut result = json!({
            "ok": true, "vt_binary": self.vt_binary, "vt_deflate": self.vt_deflate, "keys_binary": self.keys_binary,
            "mac_id": self.gw.store().secrets.mac_id,
        });
        // Whether to offer the microphone: on, and not a share page.
        if !matches!(self.who, Who::Share(_)) {
            let voice = self.gw.store().config.voice.clone();
            result["voice"] = self.gw.voice.status(&voice)["state"].clone();
            // `voice.stream_*`: words shown as they are said.
            result["voice_stream"] = json!(true);
        }
        if let Some(t) = token {
            result["token"] = json!(t);
        }
        if let Who::Share(s) = &self.who {
            result["share"] = json!(s.key);
            result["share_sender"] = json!(s.sender);
        }

        // The timeline: what came after the page's `since_seq` when the core
        // still has it, else the whole ring.
        let since = p["since_seq"].as_u64().filter(|n| *n > 0);
        let mut rows: Vec<Value> = Vec::new();
        let mut delta = false;
        if let Some(after) = since {
            if let Ok(r) = self.gw.core.call("message.replay", json!({"after_seq": after})).await {
                if let Some(rep) = r.get("replay").filter(|v| v.is_object()) {
                    delta = true;
                    rows = rep["messages"].as_array().cloned().unwrap_or_default();
                    let reset: Vec<Value> = rep["truncated"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|k| self.in_scope(&[k.as_str()]))
                        .cloned()
                        .collect();
                    if !reset.is_empty() {
                        result["reset_panes"] = json!(reset);
                    }
                    self.message_floor = r["seq"].as_u64().unwrap_or(0);
                }
            }
        }
        // The app replaces the core and the gateway together, so a page
        // reconnecting to a gateway that just started can find the core not
        // up yet: wait for it a while. A core still silent after that gets
        // "none", and the page keeps what it holds — answering "full" with no
        // rows told it to empty every timeline.
        let mut answered = delta;
        if !delta {
            for attempt in 0..SNAPSHOT_TRIES {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                if let Ok(r) = self.gw.core.call("message.snapshot", json!({})).await {
                    rows = r["messages"].as_array().cloned().unwrap_or_default();
                    self.message_floor = r["seq"].as_u64().unwrap_or(0);
                    answered = true;
                    break;
                }
            }
        }
        result["replay"] = json!(if delta { "delta" } else if answered { "full" } else { "none" });
        result["panes"] = json!(self.panes().await.unwrap_or_default());

        let mut out = vec![response(id, Ok(result))];
        let cards = self.gw.core.cards().borrow().clone();
        out.push(self.cards_notify(&cards));
        for row in rows.iter().filter(|r| self.in_scope(&[r["pane_session_key"].as_str(), r["pane_id"].as_str()])) {
            out.push(notify("pane.message", row.clone()));
        }
        if let Who::Device { .. } = self.who {
            if let Some(st) = self.gw.core.first_mate().borrow().clone() {
                out.push(notify("autopilot.state", (*st).clone()));
            }
        }
        out
    }

    /// A device token, or the legacy one (exchanged for a device token).
    fn sign_in_with_token(&mut self, mac: &str, token: &str) -> Result<(Who, Option<String>), &'static str> {
        let mut st = self.gw.store();
        let now = auth::now();
        let found = auth::find_device(&st.state, token).map(|d| (d.id.clone(), d.label.clone(), d.last_seen_at));
        if let Some((dev, label, seen)) = found {
            if now - seen > 60.0 {
                if let Some(d) = st.state.devices.iter_mut().find(|d| d.id == dev) {
                    d.last_seen_at = now;
                }
                let _ = st.save_state();
            }
            return Ok((Who::Device { id: dev, label }, Some(token.to_string())));
        }
        if auth::verify_legacy(&st.secrets.root_secret, &st.secrets.mac_id, mac, token) {
            drop(st);
            let label = device_label(&self.meta.user_agent);
            return Ok(self.new_device(&label, "legacy"));
        }
        Err("invalid")
    }

    fn new_device(&self, label: &str, via: &str) -> (Who, Option<String>) {
        let (device, token) = auth::issue_device(label, via);
        let who = Who::Device { id: device.id.clone(), label: device.label.clone() };
        {
            let mut st = self.gw.store();
            st.state.devices.push(device);
            let _ = st.save_state();
        }
        self.gw.emit(json!({"type": "devices.changed"}));
        (who, Some(token))
    }
}

/// "Safari on iPhone", from a User-Agent.
fn device_label(ua: &str) -> String {
    let os = [("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Macintosh", "Mac"), ("Windows", "Windows"), ("Linux", "Linux")]
        .iter()
        .find(|(k, _)| ua.contains(k))
        .map(|(_, v)| *v);
    let browser = [("Edg/", "Edge"), ("Firefox/", "Firefox"), ("CriOS/", "Chrome"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]
        .iter()
        .find(|(k, _)| ua.contains(k))
        .map(|(_, v)| *v);
    match (browser, os) {
        (Some(b), Some(o)) => format!("{b} on {o}"),
        (Some(b), None) => b.to_string(),
        (None, Some(o)) => o.to_string(),
        (None, None) => "browser".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(device_label("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0) AppleWebKit Version/17.0 Mobile Safari/604.1"), "Safari on iPhone");
        assert_eq!(device_label("Mozilla/5.0 (Macintosh) Chrome/120 Safari/537"), "Chrome on Mac");
        assert_eq!(device_label(""), "browser");
    }

    #[test]
    fn a_model_change_is_a_change_of_agent() {
        let opus = json!({"agent_type": "claudeCode", "model": "claude-opus-5-5"});
        assert_ne!(agent_of(&opus), agent_of(&json!({"agent_type": "claudeCode", "model": "claude-sonnet-5-5"})));
        assert_ne!(agent_of(&opus), agent_of(&json!({"agent_type": "claudeCode"})));
        assert_eq!(agent_of(&opus), agent_of(&json!({"agent_type": "claudeCode", "model": "claude-opus-5-5", "effort": null})));
    }

    #[test]
    fn screen_input_is_checked() {
        assert_eq!(screen_input("screen.pointer", &json!({"action": "click", "x": 0.5, "y": 1.0})).unwrap()["action"], "click");
        assert!(screen_input("screen.pointer", &json!({"action": "click", "x": 1.5, "y": 0.0})).is_err());
        assert!(screen_input("screen.pointer", &json!({"action": "rm", "x": 0.1, "y": 0.1})).is_err());
        assert_eq!(screen_input("screen.scroll", &json!({"x": 0.1, "y": 0.1, "dy": 1e9})).unwrap()["dy"], 5000.0);
        assert_eq!(screen_input("screen.key", &json!({"key": "cmd+shift+t"})).unwrap()["type"], "key");
        assert!(screen_input("screen.text", &json!({"text": ""})).is_err());
        assert_eq!(screen_input("screen.clipboard", &json!({"text": "a"})).unwrap()["type"], "clipboard");
        assert!(screen_input("screen.clipboard", &json!({"text": "x".repeat(screen::MAX_CLIPBOARD + 1)})).is_err());
    }

    #[test]
    fn share_names_both_ids() {
        let s = Shared { key: "k".into(), link_id: "l".into(), pane_id: Some("t1".into()), sender: "a".into() };
        assert!(s.names("k") && s.names("t1") && !s.names("") && !s.names("x"));
    }
}
