//! First Mate's schedules (`~/.config/seahelm/first-mate/schedules.yml`), in
//! the left column in place of the fleet (the sidebar header's clock
//! button): every job, whatever worktree is selected — research reports and
//! tasks in the user's projects — with its state, next and last run, and the
//! user's switches (enable, run now, edit, delete) and an add/edit form.
//!
//! All of it is seahelm-core's `schedule.*` (docs/first-mate-autonomy.md,
//! phase 9); this client is a user client, so its changes stand without a
//! confirmation card. Calls run off the UI thread; the list is read again
//! every 10 s while on screen and right after each change.

use std::path::Path;
use std::time::Duration;

use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, ElementId, EventEmitter, Focusable, FontWeight, SharedString, Subscription, Window};
use serde_json::{json, Map, Value};

use crate::core_client;
use crate::side_panel::{panel_header, small_icon};
use crate::text_input::{Submitted, TextInput};
use crate::tokens::{self, SYSTEM};
use crate::user_config;

const POLL_EVERY: Duration = Duration::from_secs(10);
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The panel asks its owner to close it (its ×): the fleet comes back.
pub struct CloseRequested;

/// "Open" on a project task: select this worktree.
pub struct OpenWorktree(pub String);

// ---------------------------------------------------------------------------
// When a job runs, as the form edits it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Once,
    Advanced,
}

impl Repeat {
    const ALL: [Repeat; 6] = [Self::Daily, Self::Weekdays, Self::Weekly, Self::Monthly, Self::Once, Self::Advanced];

    fn label(self) -> &'static str {
        match self {
            Self::Daily => "Every day",
            Self::Weekdays => "Weekdays",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
            Self::Once => "Once",
            Self::Advanced => "Advanced cron",
        }
    }
}

/// The form's time fields. Text as typed, checked when saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub repeat: Repeat,
    /// "HH:MM".
    pub time: String,
    /// 0 = Sunday, as cron counts.
    pub weekday: u32,
    /// Day of the month, 1–31.
    pub day: String,
    /// "YYYY-MM-DD", for Once.
    pub date: String,
    pub cron: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    Cron(String),
    /// "YYYY-MM-DD HH:MM", a one-off.
    At(String),
}

impl Default for Timing {
    fn default() -> Self {
        Self { repeat: Repeat::Daily, time: "09:00".into(), weekday: 1, day: "1".into(), date: String::new(), cron: String::new() }
    }
}

fn hour_minute(time: &str) -> Option<(u32, u32)> {
    let (h, m) = time.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

fn number(field: &str, max: u32) -> Option<u32> {
    field.parse().ok().filter(|n| *n <= max && field.bytes().all(|b| b.is_ascii_digit()))
}

impl Timing {
    /// What `schedule.add` / `schedule.update` take: a cron, or a one-off.
    pub fn when(&self) -> Result<When, String> {
        if self.repeat == Repeat::Advanced {
            let cron = self.cron.split_whitespace().collect::<Vec<_>>().join(" ");
            return if cron.split(' ').count() == 5 { Ok(When::Cron(cron)) } else { Err("A cron has five fields: minute hour day month weekday.".into()) };
        }
        let (h, m) = hour_minute(&self.time).ok_or("Time is HH:MM, as 09:30.")?;
        Ok(match self.repeat {
            Repeat::Daily => When::Cron(format!("{m} {h} * * *")),
            Repeat::Weekdays => When::Cron(format!("{m} {h} * * 1-5")),
            Repeat::Weekly => When::Cron(format!("{m} {h} * * {}", self.weekday.min(6))),
            Repeat::Monthly => {
                let d = number(self.day.trim(), 31).filter(|d| *d >= 1).ok_or("Day of the month is 1 to 31.")?;
                When::Cron(format!("{m} {h} {d} * *"))
            }
            Repeat::Once => {
                let date = self.date.trim();
                let ok = date.len() == 10
                    && date.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
                if !ok {
                    return Err("Date is YYYY-MM-DD.".into());
                }
                When::At(format!("{date} {h:02}:{m:02}"))
            }
            Repeat::Advanced => unreachable!(),
        })
    }

    /// A job's `cron` / `at` as the form shows it: a preset when the cron is
    /// one the presets write, else Advanced with the cron as it is.
    pub fn of_job(cron: Option<&str>, at: Option<&str>) -> Self {
        let mut t = Timing::default();
        if let Some(at) = at {
            if let Some((date, time)) = at.split_once(' ') {
                t.repeat = Repeat::Once;
                t.date = date.to_string();
                t.time = time.to_string();
                return t;
            }
        }
        let cron = cron.unwrap_or("").trim();
        let f: Vec<&str> = cron.split_whitespace().collect();
        let preset = match f.as_slice() {
            [m, h, dom, "*", dow] => match (number(m, 59), number(h, 23)) {
                (Some(m), Some(h)) => {
                    t.time = format!("{h:02}:{m:02}");
                    match (*dom, *dow) {
                        ("*", "*") => Some(Repeat::Daily),
                        ("*", "1-5") => Some(Repeat::Weekdays),
                        ("*", d) => number(d, 6).map(|d| {
                            t.weekday = d;
                            Repeat::Weekly
                        }),
                        (d, "*") => number(d, 31).filter(|d| *d >= 1).map(|d| {
                            t.day = d.to_string();
                            Repeat::Monthly
                        }),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        match preset {
            Some(r) => t.repeat = r,
            None => {
                t = Timing::default();
                t.repeat = Repeat::Advanced;
                t.cron = cron.to_string();
            }
        }
        t
    }
}

/// The form, as plain values.
#[derive(Clone, Debug)]
pub struct Draft {
    pub name: String,
    pub brief: String,
    pub project: bool,
    pub repo: Option<String>,
    pub agent: Option<String>,
    pub timing: Timing,
    pub max_minutes: String,
    pub enabled: bool,
    /// Kept from the job being edited; the form does not offer it.
    pub pause_above_usage: f64,
}

/// `schedule.add` / `schedule.update`'s params, absent keys left out (the
/// core refuses a null), or what is wrong with the form.
pub fn draft_params(d: &Draft) -> Result<Value, String> {
    let name = d.name.trim();
    if name.is_empty() || name.len() > 80 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("Name: letters, digits, - and _ only.".into());
    }
    let brief = d.brief.trim();
    if brief.is_empty() {
        return Err("Say what the agent should do.".into());
    }
    let max: u32 = number(d.max_minutes.trim(), 1440).filter(|n| *n >= 1).ok_or("Max minutes is 1 to 1440.")?;
    let mut p = Map::new();
    p.insert("name".into(), json!(name));
    p.insert("brief".into(), json!(brief));
    p.insert("enabled".into(), json!(d.enabled));
    p.insert("budget".into(), json!({"max_minutes": max, "pause_above_usage": d.pause_above_usage}));
    match d.timing.when()? {
        When::Cron(c) => p.insert("cron".into(), json!(c)),
        When::At(a) => p.insert("at".into(), json!(a)),
    };
    if d.project {
        let repo = d.repo.as_deref().ok_or("Pick a project.")?;
        p.insert("kind".into(), json!("project"));
        p.insert("repo".into(), json!(repo));
        if let Some(a) = &d.agent {
            p.insert("agent".into(), json!(a));
        }
    }
    Ok(Value::Object(p))
}

// ---------------------------------------------------------------------------
// What `schedule.list` says.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastRun {
    pub at: f64,
    pub finished: bool,
    pub ok: bool,
    pub timed_out: bool,
    pub summary: Option<String>,
    pub worktree_path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub name: String,
    pub cron: Option<String>,
    pub at: Option<String>,
    pub brief: String,
    pub enabled: bool,
    pub max_minutes: u32,
    pub pause_above_usage: f64,
    pub project: bool,
    pub repo: Option<String>,
    pub agent: Option<String>,
    pub status: String,
    pub when_text: String,
    pub next_run: Option<f64>,
    pub running: bool,
    pub last_run: Option<LastRun>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub jobs: Vec<Job>,
    /// Entries in the file the core cannot read, by name when they have one.
    pub invalid: Vec<String>,
    pub running: bool,
    pub paused: bool,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn parse_listing(v: &Value) -> Listing {
    let jobs = v.get("schedules").and_then(Value::as_array).into_iter().flatten().map(|j| {
        let budget = j.get("budget");
        Job {
            name: text(j, "name").unwrap_or_default(),
            cron: text(j, "cron"),
            at: text(j, "at"),
            brief: text(j, "brief").unwrap_or_default(),
            enabled: j.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            max_minutes: budget.and_then(|b| b.get("max_minutes")).and_then(Value::as_u64).unwrap_or(30) as u32,
            pause_above_usage: budget.and_then(|b| b.get("pause_above_usage")).and_then(Value::as_f64).unwrap_or(80.0),
            project: j.get("kind").and_then(Value::as_str) == Some("project"),
            repo: text(j, "repo"),
            agent: text(j, "agent"),
            status: text(j, "status").unwrap_or_default(),
            when_text: text(j, "when_text").unwrap_or_default(),
            next_run: j.get("next_run").and_then(Value::as_f64),
            running: j.get("running").and_then(Value::as_bool).unwrap_or(false),
            last_run: j.get("last_run").filter(|r| r.is_object()).map(|r| LastRun {
                at: r.get("finished_at").and_then(Value::as_f64).or_else(|| r.get("started").and_then(Value::as_f64)).unwrap_or(0.0),
                finished: r.get("finished").and_then(Value::as_bool).unwrap_or(false),
                ok: r.get("ok").and_then(Value::as_bool).unwrap_or(false),
                timed_out: r.get("timed_out").and_then(Value::as_bool).unwrap_or(false),
                summary: text(r, "summary"),
                worktree_path: text(r, "worktree_path"),
            }),
        }
    });
    let invalid = v
        .get("invalid")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|i| text(i, "name").unwrap_or_else(|| format!("entry {}", i.get("index").and_then(Value::as_u64).unwrap_or(0) + 1)))
        .collect();
    let fm = v.get("first_mate");
    Listing {
        jobs: jobs.collect(),
        invalid,
        running: fm.and_then(|f| f.get("running")).and_then(Value::as_bool).unwrap_or(false),
        paused: fm.and_then(|f| f.get("paused")).and_then(Value::as_bool).unwrap_or(false),
    }
}

/// `worktree.options`: the projects and agents a task can use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// (label, path): the folder's name, with its path when two share it.
    pub repos: Vec<(String, String)>,
    /// (id, label).
    pub agents: Vec<(String, String)>,
}

pub fn parse_options(v: &Value) -> Options {
    let pairs = |key: &str, a: &str, b: &str| -> Vec<(String, String)> {
        v.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(|r| Some((text(r, a)?, text(r, b)?))).collect()
    };
    let repos = pairs("repos", "name", "path");
    let repeated = |name: &str| repos.iter().filter(|(n, _)| n == name).count() > 1;
    Options {
        repos: repos.iter().map(|(n, p)| (if repeated(n) { format!("{n} ({})", tilde(p)) } else { n.clone() }, p.clone())).collect(),
        agents: pairs("agents", "id", "label"),
    }
}

fn tilde(path: &str) -> String {
    match std::env::var("HOME").ok().filter(|h| !h.is_empty()).and_then(|h| path.strip_prefix(&h).map(str::to_string)) {
        Some(rest) => format!("~{rest}"),
        None => path.to_string(),
    }
}

fn status_text(status: &str) -> &str {
    match status {
        "pending" => "Waiting for you to enable",
        "unconfirmed" => "Changed outside seahelm — enable to confirm",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Local time, for next and last runs.

/// The local zone's offset from UTC at `at`, seconds east; None where this
/// client cannot ask (then times read relative).
#[cfg(unix)]
fn local_offset(at: f64) -> Option<i64> {
    // SAFETY: localtime_r writes only the `tm` handed to it.
    unsafe {
        let t = at as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&t, &mut tm).is_null()).then_some(tm.tm_gmtoff as i64)
    }
}

#[cfg(not(unix))]
fn local_offset(_: f64) -> Option<i64> {
    None
}

/// (year, month 1–12, day) of a day count since 1970-01-01.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// "today 09:00", "tomorrow 09:00", "Wed 09:00" within the week ahead,
/// else "Dec 12 09:00", in a zone `offset` seconds east of UTC.
pub fn clock_text(t: f64, now: f64, offset: i64) -> String {
    let local = t.floor() as i64 + offset;
    let (day, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let today = (now.floor() as i64 + offset).div_euclid(86_400);
    let hm = format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60);
    match day - today {
        0 => format!("today {hm}"),
        1 => format!("tomorrow {hm}"),
        -1 => format!("yesterday {hm}"),
        2..=6 => format!("{} {hm}", DAYS[(day + 4).rem_euclid(7) as usize]),
        _ => {
            let (_, m, d) = civil(day);
            format!("{} {d} {hm}", MONTHS[m as usize - 1])
        }
    }
}

fn when_text(t: f64, now: f64) -> String {
    match local_offset(t) {
        Some(offset) => clock_text(t, now, offset),
        None => {
            let s = (t - now).abs();
            let span = match s {
                s if s < 3600.0 => format!("{} min", ((s / 60.0) as u64).max(1)),
                s if s < 86_400.0 => format!("{} h", (s / 3600.0) as u64),
                s => format!("{} d", (s / 86_400.0) as u64),
            };
            if t >= now { format!("in {span}") } else { format!("{span} ago") }
        }
    }
}

// ---------------------------------------------------------------------------
// The panel.

struct Form {
    /// The job being edited; None for a new one.
    editing: Option<Job>,
    name: Entity<TextInput>,
    brief: Entity<TextInput>,
    project: bool,
    repo: Option<String>,
    agent: Option<String>,
    repeat: Repeat,
    weekday: u32,
    time: Entity<TextInput>,
    day: Entity<TextInput>,
    date: Entity<TextInput>,
    cron: Entity<TextInput>,
    max_minutes: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    _submits: Vec<Subscription>,
}

pub struct SchedulesPanel {
    visible: bool,
    polling: bool,
    listing: Option<Listing>,
    /// The core did not answer the last read.
    unreachable: Option<String>,
    options: Options,
    form: Option<Form>,
    /// A job whose Delete was clicked once: the next click removes it.
    confirm_delete: Option<String>,
    /// A change in flight, by job name ("" for Turn on).
    busy: Option<String>,
    /// The last change's outcome.
    note: Option<(String, bool)>,
}

impl EventEmitter<CloseRequested> for SchedulesPanel {}
impl EventEmitter<OpenWorktree> for SchedulesPanel {}

impl SchedulesPanel {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self { visible: false, polling: false, listing: None, unreachable: None, options: Options::default(), form: None, confirm_delete: None, busy: None, note: None }
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.load(cx);
        self.load_options(cx);
        self.poll(cx);
        cx.notify();
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.confirm_delete = None;
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { core_client::call("schedule.list", json!({})) }).await;
            let _ = this.update(cx, |p, cx| {
                match r {
                    Ok(v) => {
                        p.listing = Some(parse_listing(&v));
                        p.unreachable = None;
                    }
                    Err(e) => p.unreachable = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_options(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { core_client::call("worktree.options", json!({})) }).await;
            if let Ok(v) = r {
                let _ = this.update(cx, |p, cx| {
                    p.options = parse_options(&v);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(POLL_EVERY).await;
            let go = this
                .update(cx, |p, cx| {
                    if !p.visible {
                        p.polling = false;
                        return false;
                    }
                    p.load(cx);
                    true
                })
                .unwrap_or_default();
            if !go {
                break;
            }
        })
        .detach();
    }

    /// One `schedule.*` call for `name`, then the list again.
    fn act(&mut self, name: String, method: &'static str, params: Value, done: &'static str, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(name.clone());
        self.confirm_delete = None;
        crate::notify::log("schedule.act", json!({"method": method, "name": name}));
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { core_client::call(method, params) }).await;
            let _ = this.update(cx, |p, cx| {
                p.busy = None;
                p.note = Some(match r {
                    Ok(_) => (format!("{name}: {done}"), true),
                    Err(e) => (format!("{name}: {e}"), false),
                });
                p.load(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_enabled(&mut self, name: String, on: bool, cx: &mut Context<Self>) {
        let params = json!({"name": name, "enabled": on});
        self.act(name, "schedule.set_enabled", params, if on { "enabled" } else { "disabled" }, cx);
    }

    fn run_now(&mut self, name: String, cx: &mut Context<Self>) {
        let params = json!({"name": name});
        self.act(name, "schedule.run_now", params, "started", cx);
    }

    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        if self.confirm_delete.as_deref() != Some(&name) {
            self.confirm_delete = Some(name);
            cx.notify();
            return;
        }
        let params = json!({"name": name});
        self.act(name, "schedule.remove", params, "deleted", cx);
    }

    /// `autopilot_enabled` on, as Settings ▸ First Mate writes it; the core
    /// re-reads config.json and starts First Mate on its own.
    fn turn_on(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        match user_config::set("autopilot_enabled", json!(true)) {
            Ok(()) => self.note = Some(("First Mate will start in a moment.".into(), true)),
            Err(e) => self.note = Some((format!("Not saved: {e}"), false)),
        }
        self.load(cx);
        // Read again once the core has had time to start it.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |p, cx| p.load(cx));
        })
        .detach();
        cx.notify();
    }

    fn open_form(&mut self, editing: Option<Job>, window: &mut Window, cx: &mut Context<Self>) {
        let timing = editing.as_ref().map(|j| Timing::of_job(j.cron.as_deref(), j.at.as_deref())).unwrap_or_default();
        let field = |placeholder: &str, value: &str, cx: &mut Context<Self>| {
            let (placeholder, value) = (placeholder.to_string(), value.to_string());
            cx.new(|cx| {
                let mut t = TextInput::new(placeholder, cx);
                t.set_text(&value, cx);
                t
            })
        };
        let name = field("nightly-deps", editing.as_ref().map_or("", |j| &j.name), cx);
        let brief = field("What should the agent do? (Shift+Enter for a new line)", editing.as_ref().map_or("", |j| &j.brief), cx);
        brief.update(cx, |t, _| t.set_multiline(3, 8));
        let time = field("09:00", &timing.time, cx);
        let day = field("1", &timing.day, cx);
        let date = field("2026-12-31", &timing.date, cx);
        let cron = field("0 9 * * 1-5", &timing.cron, cx);
        let max_minutes = field("30", &editing.as_ref().map_or(30, |j| j.max_minutes).to_string(), cx);
        let submits = [&name, &brief, &time, &day, &date, &cron, &max_minutes]
            .into_iter()
            .map(|e| cx.subscribe(e, |p, _, _: &Submitted, cx| p.save(cx)))
            .collect();
        window.focus(&if editing.is_some() { &brief } else { &name }.focus_handle(cx), cx);
        self.form = Some(Form {
            project: editing.as_ref().is_some_and(|j| j.project),
            repo: editing.as_ref().and_then(|j| j.repo.clone()),
            agent: editing.as_ref().and_then(|j| j.agent.clone()),
            repeat: timing.repeat,
            weekday: timing.weekday,
            editing,
            name,
            brief,
            time,
            day,
            date,
            cron,
            max_minutes,
            error: None,
            busy: false,
            _submits: submits,
        });
        self.load_options(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        if f.busy {
            return;
        }
        let read = |e: &Entity<TextInput>| e.read(cx).text().to_string();
        let draft = Draft {
            name: f.editing.as_ref().map_or_else(|| read(&f.name), |j| j.name.clone()),
            brief: read(&f.brief),
            project: f.project,
            repo: f.repo.clone(),
            agent: f.agent.clone(),
            timing: Timing { repeat: f.repeat, time: read(&f.time), weekday: f.weekday, day: read(&f.day), date: read(&f.date), cron: read(&f.cron) },
            max_minutes: read(&f.max_minutes),
            enabled: f.editing.as_ref().is_none_or(|j| j.enabled),
            pause_above_usage: f.editing.as_ref().map_or(80.0, |j| j.pause_above_usage),
        };
        let params = match draft_params(&draft) {
            Ok(p) => p,
            Err(e) => {
                f.error = Some(e);
                cx.notify();
                return;
            }
        };
        let method = if f.editing.is_some() { "schedule.update" } else { "schedule.add" };
        f.busy = true;
        f.error = None;
        crate::notify::log("schedule.save", json!({"method": method, "name": draft.name}));
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { core_client::call(method, params) }).await;
            let _ = this.update(cx, |p, cx| {
                match r {
                    Ok(_) => {
                        p.form = None;
                        p.note = Some((format!("{}: saved", draft.name.trim()), true));
                    }
                    Err(e) => {
                        if let Some(f) = p.form.as_mut() {
                            f.busy = false;
                            f.error = Some(e);
                        }
                    }
                }
                p.load(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn form_mut(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Form)) {
        if let Some(f) = self.form.as_mut() {
            change(f);
            cx.notify();
        }
    }
}

impl Render for SchedulesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.form.is_some() { self.form_view(cx).into_any_element() } else { self.list_view(cx).into_any_element() };
        let add = small_icon("plus", "schedules-add").on_click(cx.listener(|p, _: &ClickEvent, window, cx| p.open_form(None, window, cx)));
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                panel_header("Schedules")
                    .when(self.form.is_none(), |d| d.child(add))
                    .child(small_icon("refresh-cw", "schedules-refresh").on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                        p.load(cx);
                        p.load_options(cx);
                    })))
                    .child(small_icon("x", "schedules-close").on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(CloseRequested)))),
            )
            .child(div().h(px(1.)).w_full().bg(tokens::hairline()))
            .child(div().id("schedules-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().child(body))
    }
}

fn small(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_faint()).child(text.into())
}

/// A small text button.
fn link(id: impl Into<ElementId>, label: &str, tint: gpui::Rgba, disabled: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(6.))
        .h(px(20.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .text_size(px(11.))
        .text_color(if disabled { tokens::ink_faint() } else { tint })
        .when(!disabled, |d| d.cursor_pointer().hover(|s| s.bg(tokens::alpha(tint, 0.12))))
        .child(label.to_string())
}

/// One of a set of choices.
fn chip(id: impl Into<ElementId>, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(8.))
        .h(px(22.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .text_size(px(11.5))
        .border_1()
        .border_color(if active { tokens::alpha(tokens::accent(), 0.6) } else { tokens::hairline() })
        .text_color(if active { tokens::accent() } else { tokens::ink_dim() })
        .when(active, |d| d.bg(tokens::alpha(tokens::accent(), 0.1)))
        .cursor_pointer()
        .hover(|s| s.bg(tokens::row_hover()))
        .child(label.to_string())
}

fn label(text: &str) -> gpui::Div {
    div().mt(px(8.)).mb(px(3.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink_dim()).child(text.to_string())
}

fn chips() -> gpui::Div {
    div().flex().flex_row().flex_wrap().gap(px(4.))
}

impl SchedulesPanel {
    fn banner(&self, listing: &Listing, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (text, turn_on) = if !listing.running {
            ("First Mate is off — schedules won't run", true)
        } else if listing.paused {
            ("First Mate is paused — schedules won't run", false)
        } else {
            return None;
        };
        let tint = tokens::attention();
        Some(
            div()
                .m(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(tokens::alpha(tint, 0.1))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().text_size(px(11.5)).line_height(px(15.)).text_color(tokens::ink()).child(text))
                .when(turn_on, |d| d.child(link("schedules-turn-on", "Turn on", tokens::accent(), false).on_click(cx.listener(Self::turn_on)))),
        )
    }

    fn list_view(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().flex().flex_col().pb(px(10.)).font_family(SYSTEM);
        let Some(listing) = self.listing.clone() else {
            let text = match &self.unreachable {
                Some(e) => format!("seahelm-core is not answering ({e})"),
                None => "Reading schedules…".into(),
            };
            return col.child(div().p(px(14.)).child(small(text)));
        };
        if let Some(e) = &self.unreachable {
            col = col.child(div().px(px(12.)).pt(px(8.)).child(small(format!("seahelm-core is not answering ({e}); showing the last list"))));
        }
        if let Some(b) = self.banner(&listing, cx) {
            col = col.child(b);
        }
        if let Some((text, ok)) = &self.note {
            col = col.child(div().px(px(12.)).pt(px(6.)).text_size(px(11.)).text_color(if *ok { tokens::running() } else { tokens::danger() }).child(text.clone()));
        }
        if !listing.invalid.is_empty() {
            col = col.child(div().px(px(12.)).pt(px(6.)).child(small(format!("Unreadable in schedules.yml: {}", listing.invalid.join(", ")))));
        }
        if listing.jobs.is_empty() {
            return col.child(div().p(px(14.)).child(small("No schedules. + adds one: a research report, or a task in one of your projects, run at a time you pick.")));
        }
        let now = crate::fleet::now();
        for (i, job) in listing.jobs.iter().enumerate() {
            col = col.child(self.row(i, job, now, cx));
        }
        col
    }

    fn row(&self, i: usize, job: &Job, now: f64, cx: &mut Context<Self>) -> gpui::Div {
        let kind = if job.project {
            job.repo.as_deref().and_then(|r| Path::new(r).file_name()).and_then(|n| n.to_str()).unwrap_or("Project").to_string()
        } else {
            "Research".to_string()
        };
        let status_tint = match job.status.as_str() {
            "enabled" => tokens::running(),
            "pending" | "unconfirmed" => tokens::attention(),
            _ => tokens::ink_faint(),
        };
        let busy = self.busy.is_some();
        let on = job.status == "enabled";
        let (n1, n2, n3, n4) = (job.name.clone(), job.name.clone(), job.name.clone(), job.clone());
        let open = job.project.then(|| job.last_run.as_ref().and_then(|r| r.worktree_path.clone()).or(job.repo.clone())).flatten();
        let confirming = self.confirm_delete.as_deref() == Some(&job.name);
        let mut row = div()
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(tokens::hairline())
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child(job.name.clone()))
                    .child(small(kind)),
            )
            .child(div().text_size(px(11.)).line_height(px(15.)).text_color(status_tint).child(status_text(&job.status).to_string()))
            .child(small(job.when_text.clone()))
            .when_some(job.next_run.filter(|_| on), |d, t| d.child(small(format!("Next: {}", when_text(t, now)))))
            .when(job.running, |d| d.child(div().text_size(px(11.)).text_color(tokens::running()).child("Running")));
        if let Some(r) = job.last_run.as_ref().filter(|r| r.finished) {
            let how = if r.ok {
                "ok"
            } else if r.timed_out {
                "timed out"
            } else {
                "did not finish"
            };
            let mut line = format!("Last: {} · {how}", when_text(r.at, now));
            if let Some(s) = &r.summary {
                line.push_str(" · ");
                line.push_str(s.lines().next().unwrap_or(""));
            }
            row = row.child(div().truncate().text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_dim()).child(line));
        }
        let actions = div()
            .mt(px(3.))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(2.))
            .child(
                link(("sched-toggle", i), if on { "Disable" } else { "Enable" }, tokens::accent(), busy)
                    .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| p.set_enabled(n1.clone(), !on, cx))),
            )
            .child(link(("sched-run", i), "Run now", tokens::accent(), busy || job.running).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| p.run_now(n2.clone(), cx))))
            .child(link(("sched-edit", i), "Edit", tokens::accent(), busy).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| p.open_form(Some(n4.clone()), window, cx))))
            .child(
                link(("sched-delete", i), if confirming { "Confirm delete" } else { "Delete" }, tokens::danger(), busy)
                    .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| p.delete(n3.clone(), cx))),
            )
            .when_some(open, |d, path| {
                d.child(link(("sched-open", i), "Open", tokens::accent(), false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(OpenWorktree(path.clone())))))
            });
        row.child(actions)
    }

    fn form_view(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(f) = self.form.as_ref() else { return div() };
        let title = match &f.editing {
            Some(j) => format!("Edit {}", j.name),
            None => "New schedule".into(),
        };
        let mut col = div()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .font_family(SYSTEM)
            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child(title))
            .child(label("Name"))
            .child(match &f.editing {
                Some(j) => div().text_size(px(12.)).text_color(tokens::ink_dim()).child(j.name.clone()),
                None => div().child(f.name.clone()),
            })
            .child(label("What to do"))
            .child(div().child(f.brief.clone()))
            .child(label("Type"))
            .child(
                chips()
                    .child(chip("sched-kind-research", "Research", !f.project).on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.form_mut(cx, |f| f.project = false))))
                    .child(chip("sched-kind-project", "Project task", f.project).on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.form_mut(cx, |f| f.project = true)))),
            );
        if f.project {
            let mut repos = chips();
            if self.options.repos.is_empty() {
                repos = repos.child(small("No projects known to seahelm-core yet."));
            }
            for (i, (name, path)) in self.options.repos.iter().enumerate() {
                let path = path.clone();
                let active = f.repo.as_deref() == Some(path.as_str());
                repos = repos.child(chip(("sched-repo", i), name, active).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                    let path = path.clone();
                    p.form_mut(cx, |f| f.repo = Some(path));
                })));
            }
            // A project the core no longer lists, kept as the job has it.
            if let Some(r) = f.repo.as_ref().filter(|r| !self.options.repos.iter().any(|(_, p)| p == *r)) {
                repos = repos.child(chip("sched-repo-kept", &tilde(r), true));
            }
            let mut agents = chips().child(chip("sched-agent-default", "Default", f.agent.is_none()).on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.form_mut(cx, |f| f.agent = None))));
            for (i, (id, name)) in self.options.agents.iter().enumerate() {
                let id = id.clone();
                let active = f.agent.as_deref() == Some(id.as_str());
                agents = agents.child(chip(("sched-agent", i), name, active).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                    let id = id.clone();
                    p.form_mut(cx, |f| f.agent = Some(id));
                })));
            }
            if let Some(a) = f.agent.as_ref().filter(|a| !self.options.agents.iter().any(|(id, _)| id == *a)) {
                agents = agents.child(chip("sched-agent-kept", a, true));
            }
            col = col.child(label("Project")).child(repos).child(label("Agent")).child(agents);
        }
        let mut repeat = chips();
        for (i, r) in Repeat::ALL.into_iter().enumerate() {
            repeat = repeat.child(chip(("sched-repeat", i), r.label(), f.repeat == r).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| p.form_mut(cx, |f| f.repeat = r))));
        }
        col = col.child(label("When")).child(repeat);
        let field = |name: &str, input: &Entity<TextInput>, w: f32| {
            div().mt(px(6.)).flex().flex_row().items_center().gap(px(8.)).child(div().w(px(70.)).flex_none().text_size(px(11.5)).text_color(tokens::ink_dim()).child(name.to_string())).child(div().w(px(w)).child(input.clone()))
        };
        match f.repeat {
            Repeat::Advanced => col = col.child(field("Cron", &f.cron, 160.)).child(small("minute hour day month weekday, in local time")),
            r => {
                if r == Repeat::Weekly {
                    let mut days = chips().mt(px(6.));
                    for (d, name) in DAYS.iter().enumerate() {
                        let d = d as u32;
                        days = days.child(chip(("sched-day", d as usize), name, f.weekday == d).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| p.form_mut(cx, |f| f.weekday = d))));
                    }
                    col = col.child(days);
                }
                if r == Repeat::Monthly {
                    col = col.child(field("Day", &f.day, 50.));
                }
                if r == Repeat::Once {
                    col = col.child(field("Date", &f.date, 110.));
                }
                col = col.child(field("Time", &f.time, 70.));
            }
        }
        col = col.child(field("Max minutes", &f.max_minutes, 60.));
        if let Some(e) = &f.error {
            col = col.child(div().mt(px(8.)).text_size(px(11.5)).line_height(px(15.)).text_color(tokens::danger()).child(e.clone()));
        }
        col.child(
            div()
                .mt(px(12.))
                .flex()
                .flex_row()
                .gap(px(6.))
                .child(
                    crate::gateway_page::button("sched-save", if f.busy { "Saving…" } else { "Save" }, true, f.busy)
                        .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.save(cx))),
                )
                .child(crate::gateway_page::button("sched-cancel", "Cancel", false, f.busy).on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                    if !p.form.as_ref().is_some_and(|f| f.busy) {
                        p.form = None;
                        cx.notify();
                    }
                }))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(repeat: Repeat) -> Timing {
        Timing { repeat, time: "9:05".into(), weekday: 3, day: "12".into(), date: "2026-12-31".into(), cron: " */15  * * * * ".into() }
    }

    #[test]
    fn presets_write_the_crons_the_core_reads() {
        assert_eq!(timing(Repeat::Daily).when(), Ok(When::Cron("5 9 * * *".into())));
        assert_eq!(timing(Repeat::Weekdays).when(), Ok(When::Cron("5 9 * * 1-5".into())));
        assert_eq!(timing(Repeat::Weekly).when(), Ok(When::Cron("5 9 * * 3".into())));
        assert_eq!(timing(Repeat::Monthly).when(), Ok(When::Cron("5 9 12 * *".into())));
        assert_eq!(timing(Repeat::Once).when(), Ok(When::At("2026-12-31 09:05".into())));
        assert_eq!(timing(Repeat::Advanced).when(), Ok(When::Cron("*/15 * * * *".into())));
    }

    #[test]
    fn bad_times_are_refused() {
        let bad = |f: fn(&mut Timing)| {
            let mut t = timing(Repeat::Daily);
            f(&mut t);
            t.when().is_err()
        };
        assert!(bad(|t| t.time = "24:00".into()));
        assert!(bad(|t| t.time = "9".into()));
        assert!(bad(|t| {
            t.repeat = Repeat::Monthly;
            t.day = "0".into();
        }));
        assert!(bad(|t| {
            t.repeat = Repeat::Once;
            t.date = "31/12/2026".into();
        }));
        assert!(bad(|t| {
            t.repeat = Repeat::Advanced;
            t.cron = "0 9 * *".into();
        }));
    }

    #[test]
    fn crons_read_back_as_their_preset() {
        let back = |c: &str| Timing::of_job(Some(c), None);
        assert_eq!(back("5 9 * * *").repeat, Repeat::Daily);
        assert_eq!(back("5 9 * * *").time, "09:05");
        assert_eq!(back("0 18 * * 1-5").repeat, Repeat::Weekdays);
        let weekly = back("30 7 * * 0");
        assert_eq!((weekly.repeat, weekly.weekday), (Repeat::Weekly, 0));
        let monthly = back("0 8 15 * *");
        assert_eq!((monthly.repeat, monthly.day.as_str()), (Repeat::Monthly, "15"));
        let once = Timing::of_job(None, Some("2026-12-31 23:30"));
        assert_eq!((once.repeat, once.date.as_str(), once.time.as_str()), (Repeat::Once, "2026-12-31", "23:30"));
        for other in ["*/15 * * * *", "0 9 * 6 *", "0 9 1 * 1", "0 9 * * 1,3", "0 9 * * 7"] {
            let t = back(other);
            assert_eq!((t.repeat, t.cron.as_str()), (Repeat::Advanced, other), "{other}");
        }
        // Each preset round-trips.
        for r in [Repeat::Daily, Repeat::Weekdays, Repeat::Weekly, Repeat::Monthly] {
            let When::Cron(c) = timing(r).when().unwrap() else { panic!() };
            assert_eq!(back(&c).when().unwrap(), When::Cron(c));
        }
    }

    fn draft() -> Draft {
        Draft {
            name: "nightly".into(),
            brief: "Read the news".into(),
            project: false,
            repo: None,
            agent: None,
            timing: timing(Repeat::Daily),
            max_minutes: "30".into(),
            enabled: true,
            pause_above_usage: 80.0,
        }
    }

    #[test]
    fn params_leave_absent_keys_out() {
        let p = draft_params(&draft()).unwrap();
        assert_eq!(p, json!({"name": "nightly", "brief": "Read the news", "enabled": true, "budget": {"max_minutes": 30, "pause_above_usage": 80.0}, "cron": "5 9 * * *"}));
        let mut d = draft();
        d.project = true;
        d.repo = Some("/r/app".into());
        d.timing.repeat = Repeat::Once;
        let p = draft_params(&d).unwrap();
        assert_eq!(p["kind"], "project");
        assert_eq!(p["at"], "2026-12-31 09:05");
        assert!(p.get("cron").is_none() && p.get("agent").is_none());
        d.agent = Some("codex".into());
        assert_eq!(draft_params(&d).unwrap()["agent"], "codex");
    }

    #[test]
    fn a_bad_form_says_what_is_wrong() {
        let wrong = |f: fn(&mut Draft)| {
            let mut d = draft();
            f(&mut d);
            draft_params(&d).is_err()
        };
        assert!(wrong(|d| d.name = "has space".into()));
        assert!(wrong(|d| d.brief = "  ".into()));
        assert!(wrong(|d| d.max_minutes = "0".into()));
        assert!(wrong(|d| d.project = true), "a project task needs its project");
    }

    #[test]
    fn reads_the_listing() {
        let v = json!({
            "schedules": [{
                "name": "deps", "cron": "0 9 * * 1-5", "brief": "b", "enabled": true,
                "budget": {"max_minutes": 45, "pause_above_usage": 70.0}, "kind": "project", "repo": "/r/app",
                "status": "enabled", "when_text": "weekdays at 09:00", "next_run": 1000.0, "running": false,
                "last_run": {"started": 10.0, "finished": true, "finished_at": 20.0, "ok": true, "timed_out": false, "worktree_path": "/r/wt", "summary": "Done"}
            }, {"name": "r", "at": "2026-12-31 09:00", "brief": "b", "enabled": false, "status": "pending", "next_run": null, "last_run": null}],
            "invalid": [{"index": 2, "name": null}],
            "first_mate": {"running": true, "paused": true}
        });
        let l = parse_listing(&v);
        assert!(l.running && l.paused);
        assert_eq!(l.invalid, vec!["entry 3"]);
        let j = &l.jobs[0];
        assert!(j.project && j.enabled);
        assert_eq!((j.max_minutes, j.pause_above_usage, j.next_run), (45, 70.0, Some(1000.0)));
        let r = j.last_run.as_ref().unwrap();
        assert_eq!((r.at, r.ok, r.worktree_path.as_deref(), r.summary.as_deref()), (20.0, true, Some("/r/wt"), Some("Done")));
        assert_eq!((l.jobs[1].at.as_deref(), l.jobs[1].cron.as_deref(), l.jobs[1].last_run.as_ref()), (Some("2026-12-31 09:00"), None, None));
    }

    #[test]
    fn repeated_project_names_show_their_paths() {
        let o = parse_options(&json!({"repos": [{"name": "app", "path": "/a/app"}, {"name": "app", "path": "/b/app"}, {"name": "web", "path": "/w"}], "agents": [{"id": "codex", "label": "Codex"}]}));
        assert_eq!(o.repos[0], ("app (/a/app)".to_string(), "/a/app".to_string()));
        assert_eq!(o.repos[2].0, "web");
        assert_eq!(o.agents, vec![("codex".to_string(), "Codex".to_string())]);
    }

    #[test]
    fn times_read_against_today() {
        // 2026-12-09 is a Wednesday; UTC+8.
        let now = 1_796_788_800.0; // 2026-12-09 04:00 UTC = 12:00 +08:00
        let off = 8 * 3600;
        assert_eq!(clock_text(now, now, off), "today 12:00");
        assert_eq!(clock_text(now + 86_400.0 - 3.0 * 3600.0, now, off), "tomorrow 09:00");
        assert_eq!(clock_text(now - 86_400.0, now, off), "yesterday 12:00");
        assert_eq!(clock_text(now + 2.0 * 86_400.0, now, off), "Fri 12:00");
        assert_eq!(clock_text(now + 30.0 * 86_400.0, now, off), "Jan 8 12:00");
    }
}
