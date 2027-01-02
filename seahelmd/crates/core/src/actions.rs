//! What the core does to panes and worktrees itself: the calls First Mate
//! makes (`pane.read`, `pane.run`, `pane.send_text`, `pane.send_keys`,
//! `worktree.create`, `worktree.delete`), which any client may make too.
//! All blocking (seahelmd, git); called without the core's lock held.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use seahelm_core_registry::Registration;
use seahelm_core_types::AgentType;
use seahelmd::proto::Msg;

use crate::core::Core;
use crate::first_mate::facts::git;
use crate::rpc::{RpcError, RpcResult};

const SUBMIT_DELAY: Duration = Duration::from_millis(80);

fn s(p: &Value, k: &str) -> String {
    p.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// A pane by the core's key, a client alias, or a live session name.
fn pane(core: &Core, p: &Value) -> Result<String, RpcError> {
    let hint = s(p, "pane_id");
    if hint.is_empty() {
        return Err(RpcError::invalid_params("pane_id required"));
    }
    if let Some(id) = core.resolve_pane(&hint) {
        return Ok(id);
    }
    if seahelmd::client::connect(&hint).is_ok() {
        return Ok(hint);
    }
    Err(RpcError::pane_not_found(&hint))
}

fn send(session: &str, bytes: &[u8]) -> Result<(), RpcError> {
    seahelmd::client::request(session, &Msg::Send(bytes.to_vec()))
        .map(|_| ())
        .map_err(|e| RpcError::internal(format!("{session}: {e}")))
}

/// `source: "visible"` (the app's default, and what `seahelm pane read`
/// sends) is the screen as it stands, from seahelmd's snapshot, as the app
/// reads its surface; `"recent"` / `"history"` the scrollback's tail. With
/// no `source` (First Mate's calls) the scrollback's last 200 lines.
pub fn pane_read(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    let source = s(p, "source");
    let default_lines = if source.is_empty() { 200 } else { 100 };
    let lines = p.get("lines").and_then(Value::as_u64).unwrap_or(default_lines) as usize;
    let text = match source.as_str() {
        "" | "recent" | "history" | "scrollback" => history(&id)?,
        _ => viewport(&id)?,
    };
    Ok(json!({"pane_id": id, "text": tail(&text, lines)}))
}

/// The last `lines` lines (all of them for 0), trailing blank rows dropped.
fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.trim_end().lines().collect();
    let from = if lines == 0 { 0 } else { all.len().saturating_sub(lines) };
    all[from..].join("\n")
}

fn history(id: &str) -> Result<String, RpcError> {
    match seahelmd::client::request(id, &Msg::History) {
        Ok(Msg::Text(t)) => Ok(t),
        Ok(_) => Ok(String::new()),
        Err(e) => Err(RpcError::internal(format!("{id}: {e}"))),
    }
}

/// The screen as seahelmd holds it (`snapshot`'s `viewport`).
fn viewport(id: &str) -> Result<String, RpcError> {
    match seahelmd::client::request(id, &Msg::Snapshot) {
        Ok(Msg::Text(t)) => Ok(serde_json::from_str::<Value>(&t)
            .ok()
            .and_then(|v| v.get("viewport").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default()),
        Ok(_) => Ok(String::new()),
        Err(e) => Err(RpcError::internal(format!("{id}: {e}"))),
    }
}

const WAIT_POLL: Duration = Duration::from_millis(150);
const WAIT_DEFAULT_MS: u64 = 30_000;
const WAIT_MAX_MS: u64 = 600_000;

/// `timeout_ms` as the app reads it: 30 s by default, at most 10 minutes.
pub fn wait_timeout(p: &Value) -> Duration {
    let ms = p.get("timeout_ms").and_then(Value::as_u64).unwrap_or(WAIT_DEFAULT_MS).min(WAIT_MAX_MS);
    Duration::from_millis(ms)
}

/// `wait.output {pane_id, match, regex?, timeout_ms?}`: until the screen
/// shows `match` (a substring, or a regex with `regex: true`), polled as
/// the app polls it. `{matched: true}`, or `{matched: false, timed_out: true}`.
pub fn wait_output(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    let want = p.get("match").and_then(Value::as_str).unwrap_or_default().to_string();
    if want.is_empty() {
        return Err(RpcError::invalid_params("match required"));
    }
    let re = if p.get("regex").and_then(Value::as_bool) == Some(true) {
        Some(regex::Regex::new(&want).map_err(|_| RpcError::invalid_params(format!("invalid regex: {want}")))?)
    } else {
        None
    };
    let deadline = std::time::Instant::now() + wait_timeout(p);
    loop {
        let screen = viewport(&id)?;
        let hit = match &re {
            Some(re) => re.is_match(&screen),
            None => screen.contains(&want),
        };
        if hit {
            return Ok(json!({"matched": true}));
        }
        if std::time::Instant::now() >= deadline {
            return Ok(json!({"matched": false, "timed_out": true}));
        }
        std::thread::sleep(WAIT_POLL);
    }
}

/// Text typed into a pane, as the app's paste path types it. An AI agent's
/// TUI gets it bracketed (`ESC[200~ … ESC[201~`): typed as bare keys, a long
/// message reached Claude Code cut to its last few dozen characters — the
/// TUI guesses where a fast burst of keys starts and ends, and guessed
/// wrong. Anything else gets the bytes as they are, since nothing says it
/// asked for bracketed paste.
pub fn typed(text: &str, agent: bool) -> Vec<u8> {
    if !agent {
        return text.as_bytes().to_vec();
    }
    // The text cannot end the paste early.
    let body = text.replace("\x1b[201~", "");
    let mut out = b"\x1b[200~".to_vec();
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

pub(crate) fn runs_agent(core: &Core, id: &str) -> bool {
    core.pane_infos().iter().any(|(p, _)| p.id == id && p.agent_type.is_ai_agent())
}

/// Type and submit: the Return as a write of its own, a beat later.
pub fn pane_run(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    let command = s(p, "command");
    if command.is_empty() {
        return Err(RpcError::invalid_params("command required"));
    }
    send(&id, &typed(&command, runs_agent(core, &id)))?;
    std::thread::sleep(SUBMIT_DELAY);
    send(&id, b"\r")?;
    Ok(json!({"sent": true, "pane_id": id}))
}

/// `pane.start_agent {pane_id, agent_type}`: start an agent in a pane that
/// is a shell, as the app launches one (the yolo flag when `agent_yolo`). The
/// line is cleared first (ctrl-u) so a half-typed command is not run with it.
/// A pane that already runs an agent is refused: the text would be a prompt.
pub fn pane_start_agent(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    if runs_agent(core, &id) {
        return Err(RpcError::invalid_params("the pane already runs an agent"));
    }
    let agent = launchable(&s(p, "agent_type"))?;
    let command = bare_command(agent, crate::first_mate::UserConfig::load().agent_yolo)
        .ok_or_else(|| RpcError::invalid_params("that agent cannot be launched"))?;
    send(&id, b"\x15")?;
    send(&id, command.as_bytes())?;
    std::thread::sleep(SUBMIT_DELAY);
    send(&id, b"\r")?;
    Ok(json!({"sent": true, "pane_id": id, "command": command}))
}

pub fn pane_send_text(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    let text = p.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.is_empty() {
        return Err(RpcError::invalid_params("text required"));
    }
    send(&id, &typed(text, runs_agent(core, &id)))?;
    // `enter: true` submits it, the Return as a write of its own a beat
    // later (as `pane.run`): a TUI reading the text and the Return in one
    // read can take the Return as part of a paste and not submit.
    if p.get("enter").and_then(Value::as_bool).unwrap_or(false) {
        std::thread::sleep(SUBMIT_DELAY);
        send(&id, b"\r")?;
    }
    Ok(json!({"sent": true, "pane_id": id}))
}

pub fn pane_send_keys(core: &Core, p: &Value) -> RpcResult {
    let id = pane(core, p)?;
    let keys: Vec<String> = match p.get("keys") {
        Some(Value::String(k)) => vec![k.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => vec![],
    };
    if keys.is_empty() {
        return Err(RpcError::invalid_params("keys required"));
    }
    // Every key named right before any is pressed: half a sequence is worse
    // than none.
    let all = keys
        .iter()
        .map(|k| crate::keys::bytes(k).ok_or_else(|| RpcError::invalid_params(format!("unknown key {k}"))))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, bytes) in all.iter().enumerate() {
        if bytes == "\r" && i > 0 {
            std::thread::sleep(SUBMIT_DELAY);
        }
        send(&id, bytes.as_bytes())?;
    }
    Ok(json!({"sent": true, "pane_id": id}))
}

/// The session the GPUI client would give a worktree's first pane
/// (`workspace::session_name`), so a pane the core starts is the one that
/// client attaches when the worktree is opened.
pub fn gpui_session_name(worktree: &str) -> String {
    let base = Path::new(worktree).file_name().and_then(|n| n.to_str()).unwrap_or("worktree");
    let mut h: u32 = 2166136261;
    for b in worktree.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
    format!("gpui-{clean}-{h:08x}")
}

/// `task/<slug of the task>`, suffixed past existing branches
/// (`WorktreeCreator.branchName`).
pub fn branch_name(task: &str, existing: &[String]) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in task.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            cur.push(c);
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut slug = String::new();
    for w in words.iter().take(6) {
        if slug.len() + w.len() + 1 > 40 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(w);
    }
    if slug.is_empty() {
        slug = "agent".into();
    }
    let base = format!("task/{slug}");
    if !existing.contains(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|b| !existing.contains(b)).unwrap_or(base)
}

/// The agents a worktree or pane can be started with: the binary and its
/// skip-permissions flag, as the macOS app's `AgentType.launchCommand` /
/// `yoloFlag` have them (Cursor's agent CLI is `agent`, not the IDE shim).
pub fn launch_parts(agent: AgentType) -> Option<(&'static str, Option<&'static str>)> {
    use AgentType::*;
    Some(match agent {
        ClaudeCode => ("claude", Some("--dangerously-skip-permissions")),
        Codex => ("codex", Some("--dangerously-bypass-approvals-and-sandbox")),
        OpenCode => ("opencode", Some("--yolo")),
        Gemini => ("gemini", None),
        Cline => ("cline", None),
        Goose => ("goose", None),
        Amp => ("amp", None),
        Aider => ("aider", None),
        Cursor => ("agent", Some("--yolo")),
        Grok => ("grok", Some("--always-approve")),
        Kiro => ("kiro", None),
        Pi => ("pi", None),
        Antigravity => ("agy", Some("--dangerously-skip-permissions")),
        _ => return None,
    })
}

/// An `agent_type` from the wire (`claudeCode`, `openCode`…) that can be
/// launched; empty is Claude Code.
fn launchable(name: &str) -> Result<AgentType, RpcError> {
    if name.is_empty() {
        return Ok(AgentType::ClaudeCode);
    }
    serde_json::from_value::<AgentType>(json!(name))
        .ok()
        .filter(|a| launch_parts(*a).is_some())
        .ok_or_else(|| RpcError::invalid_params(format!("agent_type {name} cannot be launched")))
}

/// Flags an agent is always launched with, whatever the settings.
///
/// Codex (0.171+) otherwise hands its turns to one app-server daemon shared
/// by every Codex on the machine, which runs each turn's hooks and shell
/// commands with the environment of whichever pane started it: the hooks
/// then name that pane, so this one gets no timeline, and a `seahelm` call
/// from its agent speaks as another pane. `--no-daemon` keeps Codex in the
/// pane's own process. The macOS app's `AgentType.launchFlags` is the same.
pub fn always_flags(agent: AgentType) -> &'static [&'static str] {
    match agent {
        AgentType::Codex => &["--no-daemon"],
        _ => &[],
    }
}

pub(crate) fn bare_argv(agent: AgentType, yolo: bool) -> Option<Vec<String>> {
    let (bin, flag) = launch_parts(agent)?;
    let mut parts = vec![bin.to_string()];
    parts.extend(always_flags(agent).iter().map(|f| (*f).to_string()));
    if yolo {
        if let Some(f) = flag {
            parts.push(f.to_string());
        }
    }
    Some(parts)
}

pub(crate) fn bare_command(agent: AgentType, yolo: bool) -> Option<String> {
    Some(bare_argv(agent, yolo)?.join(" "))
}

/// The agent with its task as the initial prompt, split into argv elements.
fn agent_argv(agent: AgentType, task: &str, yolo: bool) -> Option<Vec<String>> {
    let mut parts = bare_argv(agent, yolo)?;
    if let Some(flag) = task_flag(agent) {
        parts.push(flag.to_string());
    }
    parts.push(task.to_string());
    Some(parts)
}

/// The agent with its task as the initial prompt, a positional argument,
/// as the macOS app launches every agent.
#[cfg(any(unix, test))]
fn agent_command(agent: AgentType, task: &str, yolo: bool) -> Option<String> {
    let flag = task_flag(agent).map(|f| format!("{f} ")).unwrap_or_default();
    Some(format!("{} {flag}{}", bare_command(agent, yolo)?, shell_quote(task)))
}

/// The flag an agent's opening prompt follows, for agents that do not take
/// it as a bare positional argument. Antigravity's `agy` reads a bare word
/// as nothing (its `-p` runs one prompt and exits); `-i` runs it and stays.
/// The macOS app's `AgentType.taskFlag` is the same.
pub fn task_flag(agent: AgentType) -> Option<&'static str> {
    match agent {
        AgentType::Antigravity => Some("-i"),
        _ => None,
    }
}

#[cfg(any(unix, test))]
fn shell_quote(s: &str) -> String {
    if cfg!(windows) {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// `worktree.create {repo_path, prompt, agent_type?}`: a new worktree beside
/// the repo (`<repo>-worktrees/<branch>`) with an agent briefed on the task,
/// in a seahelmd session the core watches. The repo's `.seahelm/setup.sh`
/// runs first, and a failed setup leaves the shell with its error.
pub fn worktree_create(core: &Core, p: &Value) -> RpcResult {
    worktree_create_with_hint(core, p, crate::first_mate::policy::is_first_mate(p))
}

/// Only First Mate's approved execution path calls this entry point.
pub(crate) fn worktree_create_first_mate(core: &Core, p: &Value) -> RpcResult {
    worktree_create_with_hint(core, p, true)
}

fn creation_branch(task: &str, p: &Value, existing: &[String], allow_hint: bool) -> String {
    let hint = s(p, "branch_hint");
    branch_name(
        if allow_hint && !hint.is_empty() {
            &hint
        } else {
            task
        },
        existing,
    )
}

fn worktree_create_with_hint(core: &Core, p: &Value, allow_hint: bool) -> RpcResult {
    let repo = PathBuf::from(s(p, "repo_path"));
    let mut task = s(p, "prompt");
    let main_repo = crate::first_mate::routing::main_repo(&s(p,"repo_path"));
    let pointer = core.memory_store().pointer(&main_repo);
    if !pointer.is_empty() { task.push_str(&format!("\n\n{pointer}")); }
    if repo.as_os_str().is_empty() || s(p, "prompt").is_empty() {
        return Err(RpcError::invalid_params("repo_path and prompt are required"));
    }
    let agent = launchable(&s(p, "agent_type"))?;
    let Some(repo) = task_repo(&repo) else {
        return folder_task(core, &PathBuf::from(s(p, "repo_path")), agent, &task, &s(p, "pane_session_key"));
    };
    let branches: Vec<String> = git(&repo, &["branch", "-a", "--format=%(refname:short)"])
        .unwrap_or_default()
        .lines()
        .map(|b| b.trim().trim_start_matches("origin/").to_string())
        .filter(|b| !b.is_empty() && !b.contains("HEAD"))
        .collect();
    let (base_name, start_ref) = crate::project_base::resolve_creation_base(&repo, &branches);
    let issue = if allow_hint && !s(p,"branch_hint").is_empty() { None } else {
        crate::first_mate::routing::linked_issue(&s(p,"prompt"), &crate::first_mate::routing::remotes(&main_repo))
    };
    let branch_template=core.memory_store().value(&main_repo,"branch naming");
    if let Some((_, n)) = &issue {
        if let Some(existing) = branches.iter().find(|b| crate::first_mate::routing::issue_branch_matches(b, *n,branch_template.as_deref())) {
            return Ok(json!({"existing": existing, "issue": n, "created": false}));
        }
    }
    let branch = if let Some((_, n)) = issue {
        issue_branch(n, &s(p, "prompt"), branch_template.as_deref())
    } else { creation_branch(&s(p, "prompt"), p, &branches, allow_hint) };
    if git(&repo, &["check-ref-format", "--branch", &branch]).is_none() { return Err(RpcError::invalid_params("invalid branch naming convention")); }
    let name = repo.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    let path = repo.parent().unwrap_or(&repo).join(format!("{name}-worktrees")).join(&branch);
    if path.exists() {
        return Err(RpcError::invalid_params(format!("{} exists", path.display())));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RpcError::internal(e.to_string()))?;
    }
    let mut add_cmd = seahelmd::platform::background_command("git");
    if cfg!(windows) {
        add_cmd.args(["-c", "core.longpaths=true"]);
    }
    let out = add_cmd
        .arg("-C")
        .arg(&repo)
        .args(["worktree", "add", "-b", &branch])
        .arg(&path)
        .arg(&start_ref)
        .output()
        .map_err(|e| RpcError::internal(e.to_string()))?;
    if !out.status.success() {
        return Err(RpcError::internal(format!("git worktree add: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    crate::project_base::record_worktree_base(&path.to_string_lossy(), &base_name);
    if agent == AgentType::Antigravity {
        crate::antigravity_trust::trust(&path);
    } else {
        crate::antigravity_trust::inherit_trust(&repo, &path);
    }
    let path_s = worktree_display_path(&path);
    let launch = agent_argv(agent, &task, crate::first_mate::UserConfig::load().agent_yolo).unwrap_or_default();
    let setup = find_setup_script(&path, &repo);
    let session = gpui_session_name(&path_s);
    start_session(&session, &path, setup.as_deref(), &repo, &launch).map_err(RpcError::internal)?;
    core.register_pane(Registration {
        pane: session.clone(),
        alias: None,
        worktree_path: path_s.clone(),
        project: name.to_string(),
        branch: branch.clone(),
        agent_type: agent,
        started_at: Some(seahelm_core_types::now()),
    });
    core.note_made_worktree(&path_s);
    Ok(json!({"worktree_path": path_s, "branch": branch, "pane_session_key": session}))
}

/// The repository a task for `dir` gets a worktree of, or None when the task
/// runs in `dir` itself: a folder project (`discovery::is_folder`: no git, or
/// a project a client added inside another repository), or a repository with
/// no commit yet, which has nothing to branch a worktree from. Any other
/// directory in a repository (a caller naming a subdirectory) stands for its
/// repository, as it always has.
fn task_repo(dir: &Path) -> Option<PathBuf> {
    let top = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?.trim());
    if !same_dir(&top, dir) {
        let projects = crate::discovery::client_projects(&crate::rpc::config_dir());
        if projects.iter().any(|p| same_dir(Path::new(p), dir)) {
            return None;
        }
    }
    git(&top, &["rev-parse", "--verify", "-q", "HEAD"])?;
    Some(top)
}

/// A task in a folder: a new pane in the folder itself running the agent
/// with the task, beside whatever panes are there already. No branch, no
/// worktree; the folder is the "worktree" every client files the pane under.
/// `wanted` is the session name a client asks for (the GPUI client names the
/// pane it is about to add there); it must be free.
fn folder_task(core: &Core, dir: &Path, agent: AgentType, task: &str, wanted: &str) -> RpcResult {
    if !dir.is_dir() {
        return Err(RpcError::invalid_params(format!("{} is not a directory", dir.display())));
    }
    let folder = dir.to_string_lossy().to_string();
    let session = if wanted.is_empty() {
        free_session_name(core, &folder)?
    } else if core.pane_row(wanted).is_none() && seahelmd::client::socket_path(wanted).is_ok_and(|p| !p.exists()) {
        wanted.to_string()
    } else {
        return Err(RpcError::invalid_params(format!("session {wanted} is taken")));
    };
    if agent == AgentType::Antigravity {
        crate::antigravity_trust::trust(dir);
    }
    let launch = agent_argv(agent, task, crate::first_mate::UserConfig::load().agent_yolo).unwrap_or_default();
    start_session(&session, dir, None, dir, &launch).map_err(RpcError::internal)?;
    core.register_pane(Registration {
        pane: session.clone(),
        alias: None,
        worktree_path: folder.clone(),
        project: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        branch: String::new(),
        agent_type: agent,
        started_at: Some(seahelm_core_types::now()),
    });
    Ok(json!({"worktree_path": folder, "branch": "", "pane_session_key": session, "folder": true}))
}

/// A session name for another pane in `worktree` that nothing uses yet.
fn free_session_name(core: &Core, worktree: &str) -> Result<String, RpcError> {
    let base = gpui_session_name(worktree);
    (2..1000)
        .map(|n| format!("{base}-{n}"))
        .find(|name| core.pane_row(name).is_none() && seahelmd::client::socket_path(name).map(|p| !p.exists()).unwrap_or(false))
        .ok_or_else(|| RpcError::internal("no free session name"))
}

/// The worktree's path as `git worktree list --porcelain` spells it, so the
/// session key `gpui_session_name` hashes matches what the GPUI client hashes
/// when it reads the fleet from git (forward slashes on Windows, resolved
/// symlinks everywhere).
fn worktree_display_path(path: &Path) -> String {
    if let Some(top) = git(path, &["rev-parse", "--show-toplevel"]) {
        let trimmed = top.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let raw = path.to_string_lossy().to_string();
    if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw
    }
}

fn find_setup_script(path: &Path, repo: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    let names = [".seahelm/setup.cmd", ".seahelm/setup.bat"];
    #[cfg(not(windows))]
    let names = [".seahelm/setup.sh"];
    for dir in [path, repo] {
        for name in names {
            let p = dir.join(name);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Whether `arg` can be passed straight to `cmd.exe /k` as a split argv item
/// without cmd's parser truncating newlines, expanding `%VAR%`, or splitting
/// around embedded quotes / shell metacharacters.
#[cfg(any(windows, test))]
fn cmd_direct_safe(arg: &str) -> bool {
    !arg.chars().any(|c| matches!(c, '\n' | '\r' | '%' | '"' | '&' | '|' | '<' | '>' | '^'))
}

#[cfg(any(windows, test))]
fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Build the Windows `cmd.exe /k …` argv (and optional `SEAHELM_INIT_TASK`
/// env value) to launch `launch` after an optional `setup` script.
///
/// Passing one pre-quoted string to `cmd.exe /k` causes Windows' C-runtime
/// quoting to escape inner `"` as `\"`, corrupting prompts and splitting on
/// spaces. Passing split argv avoids that for simple single-line prompts;
/// multi-line or metacharacter-heavy prompts (or a setup script) hop through
/// `powershell.exe -Command` with the prompt carried in `SEAHELM_INIT_TASK`
/// (cleared before the agent starts) so newlines, quotes and `%` arrive intact.
#[cfg(any(windows, test))]
fn windows_session_args(setup: Option<&Path>, launch: &[String]) -> (Vec<String>, Option<String>) {
    if setup.is_none() && !launch.is_empty() && launch.iter().all(|a| cmd_direct_safe(a)) {
        let mut args = vec!["cmd.exe".to_string(), "/k".to_string()];
        args.extend(launch.iter().cloned());
        return (args, None);
    }
    let Some((bin, rest)) = launch.split_first() else {
        return (vec!["cmd.exe".to_string()], None);
    };
    let (prefix_args, task) = match rest.split_last() {
        Some((last, head)) => (head, Some(last.clone())),
        None => (&[][..], None),
    };
    let mut invoke = format!("& {}", ps_single_quote(bin));
    for a in prefix_args {
        invoke.push(' ');
        invoke.push_str(&ps_single_quote(a));
    }
    let mut script = String::new();
    if let Some(script_path) = setup {
        script.push_str(&format!(
            "& {}; if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; ",
            ps_single_quote(&script_path.to_string_lossy())
        ));
    }
    if task.is_some() {
        script.push_str(
            "$q = [char]34; \
             $t = [regex]::Replace($env:SEAHELM_INIT_TASK, ('(\\\\*)' + $q), ('$1$1\\' + $q)); \
             Remove-Item Env:SEAHELM_INIT_TASK -ErrorAction SilentlyContinue; ",
        );
        invoke.push_str(" $t");
    }
    script.push_str(&invoke);
    (
        vec![
            "cmd.exe".into(),
            "/k".into(),
            "powershell.exe".into(),
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-Command".into(),
            script,
        ],
        task,
    )
}

/// `seahelmd new --hold 15 <session> -- <shell> -lic '<setup> && <agent>; exec <shell> -l'`
/// in the worktree: held for a client to attach, so the agent starts at the
/// pane's size when someone opens it, and on its own after that.
fn start_session(session: &str, dir: &Path, setup: Option<&Path>, repo: &Path, launch: &[String]) -> Result<(), String> {
    let mut cmd = seahelmd::platform::background_command(seahelmd_bin());
    cmd.current_dir(dir)
        .env("SEAHELM_WORKTREE", dir)
        .env("SEAHELM_REPO_ROOT", repo)
        .env("SEAHELM_ENV", "1")
        .env("SEAHELM_PANE_ID", session)
        .args(["new", "--hold", "15", session, "--"]);
    #[cfg(unix)]
    {
        let mut line = String::new();
        if let Some(script) = setup {
            line += &format!("{} && ", shell_quote(&script.to_string_lossy()));
        }
        if let Some((last, head)) = launch.split_last() {
            if !head.is_empty() {
                line += &head.join(" ");
                line.push(' ');
            }
            line += &shell_quote(last);
        }
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        cmd.args([shell.as_str(), "-lic", &format!("{line}; exec {} -l", shell_quote(&shell))]);
    }
    #[cfg(windows)]
    {
        let (args, task_env) = windows_session_args(setup, launch);
        if let Some(task) = task_env {
            cmd.env("SEAHELM_INIT_TASK", task);
        }
        cmd.args(args);
    }
    let out = cmd.output().map_err(|e| format!("seahelmd new: {e}"))?;
    if !out.status.success() {
        return Err(format!("seahelmd new: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// `$SEAHELMD_BIN`, then `seahelmd` beside this binary, then on PATH.
pub fn seahelmd_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("SEAHELMD_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let exe = format!("seahelmd{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(&exe)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(exe))
}

/// `worktree.delete {worktree_path}`: its panes' sessions killed, then
/// `git worktree remove` without force, so a worktree with uncommitted work
/// stays and the caller hears why. The branch is left.
pub fn worktree_delete(core: &Core, p: &Value) -> RpcResult {
    let path = s(p, "worktree_path");
    if path.is_empty() {
        return Err(RpcError::invalid_params("worktree_path required"));
    }
    let dir = Path::new(&path);
    // A folder project, or a folder inside some other repository (a dotfiles
    // `$HOME`): no worktree, and nothing here may end its panes.
    if git(dir, &["rev-parse", "--show-toplevel"]).is_none_or(|top| !same_dir(Path::new(top.trim()), dir)) {
        return Err(RpcError::invalid_params("not a worktree"));
    }
    let main = Some(crate::discovery::main_checkout(&path)).filter(|m| !m.is_empty()).map(std::path::PathBuf::from).ok_or_else(|| RpcError::invalid_params("not a worktree"))?;
    if same_dir(&main, dir) {
        return Err(RpcError::invalid_params("the main checkout is not deleted"));
    }
    // `git worktree remove` refuses a worktree with uncommitted work; ask
    // first, so a refusal leaves its sessions (and the agents in them)
    // running instead of ending them for nothing.
    let dirty = git(dir, &["status", "--porcelain"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
    if dirty > 0 {
        return Err(RpcError::invalid_params(format!(
            "{dirty} uncommitted change{} in {path}: commit or discard them first",
            if dirty == 1 { "" } else { "s" }
        )));
    }
    let mut sessions = core.panes_in_worktree(&path);
    let own = gpui_session_name(&path);
    if !sessions.contains(&own) {
        sessions.push(own);
    }
    for session in &sessions {
        let _ = seahelmd::client::request(session, &Msg::Kill);
        core.unregister_pane(session);
    }
    let remove = |force: bool| {
        let mut cmd = seahelmd::platform::background_command("git");
        if cfg!(windows) {
            cmd.args(["-c", "core.longpaths=true"]);
        }
        cmd.arg("-C").arg(&main).args(["worktree", "remove"]);
        if force {
            cmd.arg("--force");
        }
        cmd.arg(dir).output().map_err(|e| RpcError::internal(e.to_string()))
    };
    let mut out = remove(false)?;
    // git refuses any worktree with an initialised submodule unless forced,
    // clean or not. `git status` above already covers the submodules (their
    // changes, new commits and untracked content), so a clean tree is safe
    // to force; ask again in case something was written since.
    if !out.status.success() && refuses_for_submodules(&String::from_utf8_lossy(&out.stderr)) && is_clean(dir) {
        out = remove(true)?;
    }
    // On Windows, `git worktree remove` can still hit MAX_PATH (`Filename too
    // long`) or transient directory locks on deep `node_modules` trees even
    // with `core.longpaths=true`. Because we already verified `dirty == 0` and
    // killed the worktree's sessions, fall back to extended-length (`\\?\`)
    // removal + `git worktree prune`.
    if !out.status.success() && cfg!(windows) && failed_to_delete_fs(&String::from_utf8_lossy(&out.stderr)) {
        if remove_tree_with_retries(dir).is_ok() {
            let mut prune = seahelmd::platform::background_command("git");
            prune.args(["-c", "core.longpaths=true"]).arg("-C").arg(&main).args(["worktree", "prune"]);
            let _ = prune.output();
            core.clear_worktree_cards(&path);
            return Ok(json!({"worktree_path": path, "deleted": true}));
        }
    }
    if !out.status.success() {
        return Err(RpcError::internal(format!("git worktree remove: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    core.clear_worktree_cards(&path);
    Ok(json!({"worktree_path": path, "deleted": true}))
}

/// `git worktree remove`'s refusal of a worktree that has initialised
/// submodules, which it gives whether or not the tree is clean.
fn refuses_for_submodules(stderr: &str) -> bool {
    stderr.contains("containing submodules cannot be moved or removed")
}

/// `git worktree remove` failed at the filesystem deletion step (e.g. Windows
/// MAX_PATH `Filename too long` or transient handle release after killing the
/// worktree's shell), NOT because the worktree has uncommitted changes.
fn failed_to_delete_fs(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("filename too long") || lower.contains("failed to delete")
}

fn remove_tree_with_retries(dir: &Path) -> std::io::Result<()> {
    let mut last_err = None;
    for attempt in 0..5 {
        match remove_tree_long_path(dir) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(150 * (attempt as u64 + 1)));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("failed to remove directory")))
}

/// Recursively remove `dir` using Windows extended-length (`\\?\`) paths so
/// trees exceeding MAX_PATH (260 chars, e.g. `node_modules`) delete cleanly,
/// clearing read-only attributes and unlinking junctions/symlinks without
/// recursing into their targets.
fn remove_tree_long_path(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() && std::fs::symlink_metadata(dir).is_err() {
        return Ok(());
    }
    let root = to_long_path(dir);
    remove_entry_recursive(&root)
}

fn to_long_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(canon) = path.canonicalize() {
            return canon;
        }
        let s = path.to_string_lossy().replace('/', "\\");
        if s.starts_with(r"\\?\") {
            PathBuf::from(s)
        } else if let Some(rest) = s.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{rest}"))
        } else if s.as_bytes().get(1) == Some(&b':') {
            PathBuf::from(format!(r"\\?\{s}"))
        } else {
            path.to_path_buf()
        }
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn clear_readonly(path: &Path, meta: &std::fs::Metadata) {
    let mut perms = meta.permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(path, perms);
    }
}

fn remove_entry_recursive(path: &Path) -> std::io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // Never recurse into symlinks or Windows NTFS junctions (e.g. pnpm node_modules).
    if is_reparse_or_symlink(&meta) {
        clear_readonly(path, &meta);
        return std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            remove_entry_recursive(&entry.path())?;
        }
        clear_readonly(path, &meta);
        std::fs::remove_dir(path)
    } else {
        clear_readonly(path, &meta);
        std::fs::remove_file(path)
    }
}

fn is_clean(dir: &Path) -> bool {
    git(dir, &["status", "--porcelain"]).is_some_and(|s| s.trim().is_empty())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_get_text_as_one_bracketed_paste() {
        assert_eq!(typed("ls -la", false), b"ls -la".to_vec());
        assert_eq!(typed("给运动场馆\n\n[seahelm projects] []", true), "\x1b[200~给运动场馆\n\n[seahelm projects] []\x1b[201~".as_bytes().to_vec());
        // A paste end inside the text is dropped, so it cannot end the paste.
        assert_eq!(typed("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~".to_vec());
    }

    #[test]
    fn branch_hints_require_first_mate_execution() {
        let params = json!({"branch_hint":"12 login","_task":{"key":"#12"}});
        assert_eq!(
            creation_branch("ordinary task", &params, &[], false),
            branch_name("ordinary task", &[])
        );
        assert_eq!(
            creation_branch("ordinary task", &params, &[], true),
            branch_name("12 login", &[])
        );
    }

    #[test]
    fn every_agent_the_macos_app_launches_can_be_started() {
        for (wire, cmd) in [
            ("", "claude"),
            ("claudeCode", "claude"),
            ("codex", "codex --no-daemon"),
            ("openCode", "opencode"),
            ("gemini", "gemini"),
            ("cursor", "agent"),
            ("grok", "grok"),
            ("pi", "pi"),
            ("antigravity", "agy"),
        ] {
            let agent = launchable(wire).unwrap();
            assert_eq!(bare_command(agent, false).as_deref(), Some(cmd), "{wire}");
        }
        assert_eq!(bare_command(AgentType::OpenCode, true).as_deref(), Some("opencode --yolo"));
        assert_eq!(bare_command(AgentType::Gemini, true).as_deref(), Some("gemini"), "no flag known");
        // Off the shared daemon whatever the settings, the yolo flag after it.
        assert_eq!(bare_command(AgentType::Codex, true).as_deref(), Some("codex --no-daemon --dangerously-bypass-approvals-and-sandbox"));
        assert!(launchable("npm").is_err());
        assert!(launchable("nonsense").is_err());
        if !cfg!(windows) {
            assert_eq!(agent_command(AgentType::Aider, "fix it", false).as_deref(), Some("aider 'fix it'"));
            // agy takes its opening prompt after -i, not as a bare word.
            assert_eq!(
                agent_command(AgentType::Antigravity, "fix it", true).as_deref(),
                Some("agy --dangerously-skip-permissions -i 'fix it'")
            );
        }
    }

    #[test]
    fn branch_names_from_tasks() {
        assert_eq!(branch_name("Fix the login 500 on /api/session!", &[]), "task/fix-the-login-500-on-api");
        assert_eq!(branch_name("修复登录", &[]), "task/agent");
        let taken = vec!["task/fix-ci".to_string(), "task/fix-ci-2".to_string()];
        assert_eq!(branch_name("fix ci", &taken), "task/fix-ci-3");
    }

    #[test]
    fn session_names_match_the_gpui_clients() {
        // What workspace::session_name gives for the same path.
        assert_eq!(gpui_session_name("/w/repo"), "gpui-repo-cc861fb8");
        assert!(gpui_session_name("/w/task/a b").starts_with("gpui-a_b-"));
    }

    #[test]
    fn tails_count_lines_from_the_end() {
        assert_eq!(tail("a\nb\nc\n\n", 2), "b\nc");
        assert_eq!(tail("a\nb", 0), "a\nb");
        assert_eq!(tail("a\nb", 9), "a\nb");
    }

    #[test]
    fn wait_timeouts_read_as_the_apps() {
        assert_eq!(wait_timeout(&json!({})), Duration::from_secs(30));
        assert_eq!(wait_timeout(&json!({"timeout_ms": 1500})), Duration::from_millis(1500));
        assert_eq!(wait_timeout(&json!({"timeout_ms": 9_000_000})), Duration::from_secs(600));
    }

    #[test]
    fn installed_agents_checks_every_launchable_ai_agent() {
        let got = installed_agents(|bin| matches!(bin, "claude" | "opencode" | "gemini" | "agent" | "agy"));
        let ids: Vec<&str> = got.iter().filter_map(|v| v["id"].as_str()).collect();
        let labels: Vec<&str> = got.iter().filter_map(|v| v["label"].as_str()).collect();
        assert_eq!(ids, vec!["claudeCode", "openCode", "gemini", "cursor", "antigravity"]);
        assert_eq!(labels, vec!["Claude Code", "OpenCode", "Gemini", "Cursor", "Antigravity"]);
    }

    #[test]
    fn windows_session_args_splits_simple_launch_and_uses_env_for_multiline() {
        let simple = agent_argv(AgentType::Antigravity, "fix the bug", true).unwrap();
        let (args, env) = windows_session_args(None, &simple);
        assert_eq!(args, vec!["cmd.exe", "/k", "agy", "--dangerously-skip-permissions", "-i", "fix the bug"]);
        assert_eq!(env, None);

        let multi = agent_argv(AgentType::Antigravity, "line 1\nline 2 \"quoted\" %PATH%", true).unwrap();
        let (args, env) = windows_session_args(None, &multi);
        assert_eq!(&args[..5], &["cmd.exe", "/k", "powershell.exe", "-NoLogo", "-NoProfile"]);
        assert!(!args[6].contains('"'), "script must stay quote-free for cmd.exe /k: {}", args[6]);
        assert!(args[6].contains("& 'agy' '--dangerously-skip-permissions' '-i' $t"), "{}", args[6]);
        assert_eq!(env.as_deref(), Some("line 1\nline 2 \"quoted\" %PATH%"));
    }

    #[test]
    fn worktree_display_path_matches_git_worktree_list() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-q", "--allow-empty", "-m", "init"],
        ] {
            assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success());
        }
        let wt = tmp.path().join("repo-worktrees").join("task/demo");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["worktree", "add", "-q", "-b", "task/demo"])
            .arg(&wt)
            .output()
            .unwrap()
            .status
            .success());
        let list = git(&repo, &["worktree", "list", "--porcelain"]).unwrap();
        let listed: Vec<&str> = list.lines().filter_map(|l| l.strip_prefix("worktree ")).collect();
        let displayed = worktree_display_path(&wt);
        assert!(listed.contains(&displayed.as_str()), "displayed={displayed:?} not in {listed:?}");
    }
}

/// `worktree.options`: what a remote "new worktree" form offers — the repos
/// of the worktrees clients list, and the agents on PATH.
pub fn worktree_options(core: &Core) -> Value {
    let mut repos: Vec<Value> = core
        .repos()
        .into_iter()
        .map(|path| {
            let name = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or(&path).to_string();
            json!({"name": name, "path": path})
        })
        .collect();
    repos.sort_by_key(|r| r["name"].as_str().unwrap_or("").to_lowercase());
    let agents = installed_agents(on_path);
    json!({"repos": repos, "agents": agents})
}

fn installed_agents(is_on_path: impl Fn(&str) -> bool) -> Vec<Value> {
    AgentType::ai_agents()
        .iter()
        .copied()
        .filter_map(|agent| {
            let bin = agent.launch_bin()?;
            if !is_on_path(bin) {
                return None;
            }
            let id = crate::first_mate::pane::Agent(agent).raw();
            Some(json!({"id": id, "label": agent.display_name()}))
        })
        .collect()
}

fn on_path(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    #[cfg(windows)]
    {
        let mut exts: Vec<String> = std::env::var("PATHEXT")
            .unwrap_or_default()
            .split(';')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|e| if e.starts_with('.') { e.to_ascii_lowercase() } else { format!(".{}", e.to_ascii_lowercase()) })
            .collect();
        for required in [".exe", ".cmd", ".bat", ".com"] {
            if !exts.iter().any(|e| e == required) {
                exts.push(required.to_string());
            }
        }
        std::env::split_paths(&paths).any(|d| {
            d.join(bin).is_file() || exts.iter().any(|ext| d.join(format!("{bin}{ext}")).is_file())
        })
    }
    #[cfg(not(windows))]
    {
        let exe = format!("{bin}{}", std::env::consts::EXE_SUFFIX);
        std::env::split_paths(&paths).any(|d| d.join(&exe).is_file())
    }
}

/// `pane.new {worktree_path | pane_session_key, agent_type?}`: a new
/// session in that worktree (the user's shell, or the agent), registered
/// here. Where it goes on screen is up to whoever draws the worktree: the
/// app files it as a new split leaf when it hears `pane.registered`.
pub fn pane_new(core: &Core, p: &Value) -> RpcResult {
    let mut worktree = s(p, "worktree_path");
    let mut like: Option<Value> = None;
    if worktree.is_empty() {
        let hint = s(p, "pane_session_key");
        let hint = if hint.is_empty() { s(p, "pane_id") } else { hint };
        let pane = core.resolve_pane(&hint).ok_or_else(|| RpcError::invalid_params("worktree_path or a known pane required"))?;
        like = core.pane_row(&pane);
        worktree = like.as_ref().and_then(|r| r["worktree_path"].as_str()).unwrap_or_default().to_string();
    }
    let dir = PathBuf::from(&worktree);
    if worktree.is_empty() || !dir.is_dir() {
        return Err(RpcError::invalid_params("no such worktree"));
    }
    if like.is_none() {
        like = core.panes_in_worktree(&worktree).first().and_then(|k| core.pane_row(k));
    }
    let agent = match s(p, "agent_type").as_str() {
        "" | "shell" => None,
        other => Some(launchable(other)?),
    };
    let session = free_session_name(core, &worktree)?;
    let launch = agent.and_then(|a| bare_argv(a, crate::first_mate::UserConfig::load().agent_yolo));
    start_plain_session(&session, &dir, launch.as_deref()).map_err(RpcError::internal)?;
    let field = |k: &str| like.as_ref().and_then(|r| r[k].as_str()).unwrap_or_default().to_string();
    let project = Some(field("project")).filter(|p| !p.is_empty()).unwrap_or_else(|| {
        let main = crate::discovery::main_checkout(&dir.to_string_lossy());
        Path::new(&main).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    });
    core.register_pane(Registration {
        pane: session.clone(),
        alias: None,
        worktree_path: worktree.clone(),
        project,
        branch: field("branch"),
        agent_type: agent.unwrap_or_default(),
        started_at: Some(seahelm_core_types::now()),
    });
    Ok(json!({"pane_session_key": session, "worktree_path": worktree}))
}

/// `pane.start_session {pane_session_key | pane_id}`: start a known pane's
/// seahelmd session if nothing runs it yet, as its login shell in its
/// worktree, held for the client about to attach. A desktop pane gets its
/// session only once a window shows it (`seahelmd attach` makes it), so a
/// worktree an agent added stands listed with no session until then: a web
/// page opening it first has nothing to attach to. A pane that ran an agent
/// is left alone: bringing it back (its resume command) is the app's.
/// `{started}`: false when the session was already running.
pub fn pane_start_session(core: &Core, p: &Value) -> RpcResult {
    let hint = ["pane_session_key", "pane_id", "pane"].iter().map(|k| s(p, k)).find(|h| !h.is_empty()).ok_or_else(|| RpcError::invalid_params("pane required"))?;
    let pane = core.resolve_pane(&hint).ok_or_else(|| RpcError::invalid_params("unknown pane"))?;
    if seahelmd::client::connect(&pane).is_ok() {
        return Ok(json!({"started": false, "pane_session_key": pane}));
    }
    if runs_agent(core, &pane) {
        return Err(RpcError::invalid_params("the pane ran an agent; its client restores it"));
    }
    let row = core.pane_row(&pane).unwrap_or_default();
    let worktree = row["worktree_path"].as_str().unwrap_or_default();
    let dir = PathBuf::from(worktree);
    if worktree.is_empty() || !dir.is_dir() {
        return Err(RpcError::invalid_params("no such worktree"));
    }
    start_plain_session(&pane, &dir, None).map_err(RpcError::internal)?;
    Ok(json!({"started": true, "pane_session_key": pane}))
}

/// The user's login shell, or `<agent>; exec <shell> -l`, held for a client.
fn start_plain_session(session: &str, dir: &Path, launch: Option<&[String]>) -> Result<(), String> {
    let mut cmd = seahelmd::platform::background_command(seahelmd_bin());
    // The pane context an app pane's session gets (`Station.seahelmdAttachCommand`).
    cmd.current_dir(dir).env("SEAHELM_ENV", "1").env("SEAHELM_PANE_ID", session).args(["new", "--hold", "15", session, "--"]);
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        match launch {
            Some(l) if !l.is_empty() => cmd.args([shell.as_str(), "-lic", &format!("{}; exec {} -l", l.join(" "), shell_quote(&shell))]),
            _ => cmd.args([shell.as_str(), "-l"]),
        };
    }
    #[cfg(windows)]
    match launch {
        Some(l) if !l.is_empty() => {
            cmd.args(["cmd.exe", "/k"]).args(l);
        }
        _ => {
            cmd.args(["cmd.exe"]);
        }
    };
    let out = cmd.output().map_err(|e| format!("seahelmd new: {e}"))?;
    if !out.status.success() {
        return Err(format!("seahelmd new: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// `pane.close {pane}`: its session ended and the pane forgotten, with
/// `pane.closed {by_request: true}` so the client drawing it removes it.
pub fn pane_close(core: &Core, p: &Value) -> RpcResult {
    let hint = ["pane", "pane_session_key", "pane_id"].iter().map(|k| s(p, k)).find(|h| !h.is_empty()).ok_or_else(|| RpcError::invalid_params("pane required"))?;
    let pane = core.resolve_pane(&hint).ok_or_else(|| RpcError::invalid_params("unknown pane"))?;
    if pane == crate::first_mate::policy::SESSION {
        return Err(RpcError::invalid_params("First Mate's session is not closed this way"));
    }
    let _ = seahelmd::client::request(&pane, &Msg::Kill);
    core.close_pane(&pane);
    Ok(json!({"closed": true, "pane_session_key": pane}))
}

/// A user-learned template from project memory, otherwise the issue default.
fn issue_branch(n: u64, task: &str, template: Option<&str>) -> String {
    let slug = branch_name(task, &[]).trim_start_matches("task/").to_string();
    template.unwrap_or("fix/{n}-{slug}").replace("{n}", &n.to_string()).replace("{slug}", &slug)
}
#[cfg(test)]
mod issue_branch_tests {
    use super::*;
    #[test]
    fn learned_branch_template_dedupes_before_creating_or_launching() {
        let tmp=tempfile::tempdir().unwrap(); let repo=tmp.path().join("repo"); std::fs::create_dir(&repo).unwrap();
        for args in [vec!["init","-b","main"],vec!["-c","user.name=Test","-c","user.email=test@example.invalid","commit","--allow-empty","-m","init"],vec!["remote","add","origin","https://github.com/o/r.git"],vec!["branch","bug/42-login"]] {
            assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success());
        }
        let core=Core::for_test(tmp.path());
        let root=crate::first_mate::routing::main_repo(repo.to_str().unwrap());
        core.memory_store().note(&root,"branch naming: bug/{n}-{slug}","user").unwrap();
        let result=worktree_create(&core,&json!({"repo_path":repo,"prompt":"https://github.com/o/r/issues/42 login"})).unwrap();
        assert_eq!(result["created"],false); assert_eq!(result["existing"],"bug/42-login");
        assert!(core.live_worktrees().is_empty());
    }

    #[test]
    fn a_clean_worktree_with_an_initialised_submodule_is_deleted_and_a_dirty_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(dir)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "protocol.file.allow=always"])
                .args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let (sub, repo) = (tmp.path().join("sub"), tmp.path().join("repo"));
        for d in [&sub, &repo] {
            std::fs::create_dir(d).unwrap();
            run(d, &["init", "-q", "-b", "main"]);
            run(d, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        run(&repo, &["submodule", "add", "-q", sub.to_str().unwrap(), "sub"]);
        run(&repo, &["commit", "-q", "-m", "submodule"]);
        let core = Core::for_test(tmp.path());
        for name in ["clean", "dirty"] {
            let wt = tmp.path().join(name);
            run(&repo, &["worktree", "add", "-q", "-b", name, wt.to_str().unwrap()]);
            run(&wt, &["submodule", "update", "-q", "--init"]);
        }
        std::fs::write(tmp.path().join("dirty/sub/scratch.txt"), "x").unwrap();

        let clean = tmp.path().join("clean");
        assert_eq!(worktree_delete(&core, &json!({"worktree_path": clean})).unwrap()["deleted"], true);
        assert!(!clean.exists());
        let dirty = tmp.path().join("dirty");
        assert!(worktree_delete(&core, &json!({"worktree_path": dirty})).is_err(), "untracked content in a submodule is work");
        assert!(dirty.join("sub/scratch.txt").exists());
    }

    #[test] fn issue_branch_uses_the_learned_template_or_default() {
        assert_eq!(issue_branch(42, "login crashes", None), "fix/42-login-crashes");
        assert_eq!(issue_branch(42, "login crashes", Some("bug/{n}/{slug}")), "bug/42/login-crashes");
    }
}

#[cfg(test)]
mod folder_project_tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid"])
            .args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn a_task_gets_a_worktree_only_where_there_is_a_commit_to_branch_from() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(task_repo(&folder), None, "a folder runs its tasks in place");

        run(&folder, &["init", "-q", "-b", "main"]);
        assert_eq!(task_repo(&folder), None, "git init alone leaves nothing to branch from");

        run(&folder, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let top = task_repo(&folder).expect("a repository with a commit");
        assert!(same_dir(&top, &folder));

        let sub = folder.join("drafts");
        std::fs::create_dir(&sub).unwrap();
        assert!(task_repo(&sub).is_some_and(|t| same_dir(&t, &folder)), "a subdirectory stands for its repository");
    }

    #[test]
    fn a_folder_is_never_deleted_as_a_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        let core = Core::for_test(tmp.path());
        let err = worktree_delete(&core, &json!({"worktree_path": folder})).unwrap_err();
        assert_eq!(err.message, "not a worktree");
        assert!(folder.exists());
    }

    #[test]
    fn removes_directory_trees_exceeding_windows_max_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("wt-long");
        std::fs::create_dir(&root).unwrap();
        let mut deep = to_long_path(&root);
        for i in 0..10 {
            deep = deep.join(format!("segment-{i:02}-aaaaaaaaaaaaaaaaaaaa"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        let file = deep.join("readonly.txt");
        std::fs::write(&file, b"hi").unwrap();
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).unwrap();

        assert!(deep.to_string_lossy().len() > 260);
        remove_tree_long_path(&root).unwrap();
        assert!(!root.exists());
    }
}
