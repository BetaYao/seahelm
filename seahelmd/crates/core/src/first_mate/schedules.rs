//! Schedules beyond research (`research.rs` keeps the file, the approvals and
//! the RPCs): one-off times, the words a schedule's time reads as, the next
//! time it fires, project tasks — an agent started on a task in a project of
//! the user's, in a worktree of its own, reported on a card when its turn
//! ends — and schedules an agent added, which wait on the user's yes.
use super::research::{Job, Kind};
use super::{budget, lang::Lang, Action, Cron, FirstMate, Level, Local};
use seahelm_core_registry::cards::CardKind;
use seahelm_core_types::AgentStatus;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

/// Project tasks running at once, across every schedule.
pub const MAX_PROJECT_RUNS: usize = 3;
/// A one-off missed by more than this (First Mate was off) is dropped, not run.
const MISSED_AFTER: f64 = 6.0 * 3600.0;
/// A run whose agent never reads as busy is taken as done once idle this long.
const NEVER_BUSY: f64 = 180.0;
/// Characters of the agent's last reply on the done card.
const SUMMARY_CHARS: usize = 280;

/// "2026-12-10 15:00" (or with a `T`) → its fields, checked.
pub fn parse_at(text: &str) -> Option<(i64, u32, u32, u32, u32)> {
    let text = text.trim();
    let (date, time) = text.split_once([' ', 'T'])?;
    let mut d = date.split('-');
    let (y, m, day) = (d.next()?.parse::<i64>().ok()?, d.next()?.parse::<u32>().ok()?, d.next()?.parse::<u32>().ok()?);
    let mut t = time.trim().split(':');
    let (h, mi) = (t.next()?.parse::<u32>().ok()?, t.next()?.parse::<u32>().ok()?);
    if d.next().is_some() || t.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) || h > 23 || mi > 59 {
        return None;
    }
    // 2026-02-31 is not a day: it must come back as itself.
    let back = Local::with_offset(days_from_civil(y, m, day) as f64 * 86_400.0, 0);
    (back.year == y && back.month == m && back.day == day).then_some((y, m, day, h, mi))
}

/// The Unix time of a one-off, in the system's local time.
pub fn at_unix(text: &str) -> Option<f64> {
    let (y, m, d, h, mi) = parse_at(text)?;
    let naive = days_from_civil(y, m, d) * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60;
    let offset = crate::usage::local_offset(naive as f64);
    Some((naive - offset) as f64)
}

/// Howard Hinnant's days_from_civil: (year, month, day) → days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let (m, d) = (i64::from(m), i64::from(d));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Where a one-off stands at `now`.
#[derive(Debug, PartialEq)]
pub enum AtDue {
    NotYet,
    Due,
    Missed,
}

pub fn at_due(at: &str, now: f64) -> AtDue {
    match at_unix(at) {
        Some(t) if now < t => AtDue::NotYet,
        Some(t) if now - t < MISSED_AFTER => AtDue::Due,
        _ => AtDue::Missed,
    }
}

/// When a job fires next, from `now`: its one-off time, or the cron's next
/// matching minute within a year. None when it never will.
pub fn next_run(j: &Job, now: f64) -> Option<f64> {
    if let Some(at) = &j.at {
        return at_unix(at).filter(|t| now - t < MISSED_AFTER);
    }
    let cron = Cron::parse(&j.cron)?;
    let offset = crate::usage::local_offset(now);
    let mut t = (now / 60.0).floor() * 60.0 + 60.0;
    for _ in 0..(366 * 24 * 60) {
        if cron.matches(&Local::with_offset(t, offset)) {
            return Some(t);
        }
        t += 60.0;
    }
    None
}

const WEEKDAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const WEEKDAYS_ZH: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// A schedule's time in words ("工作日 9:00", "Every Monday 9:00", "Once,
/// 2026-12-10 15:00"); a cron no shape here fits reads as the cron itself.
pub fn when_text(j: &Job, lang: Lang) -> String {
    if let Some(at) = &j.at {
        return lang.pick(&format!("Once, {at}"), &format!("一次性，{at}")).to_string();
    }
    let fields: Vec<&str> = j.cron.split_whitespace().collect();
    let plain = |s: &str| s.parse::<u32>().ok();
    if let [min, hour, dom, month, "*"] = fields.as_slice() {
        if let (Some(m), Some(h), Some(d), Some(mo)) = (plain(min), plain(hour), plain(dom), plain(month)) {
            if (1..=31).contains(&d) && (1..=12).contains(&mo) {
                const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
                let clock = format!("{h}:{m:02}");
                let en = format!("Every year, {} {d} {clock}", MONTHS_EN[mo as usize - 1]);
                let zh = format!("每年 {mo} 月 {d} 日 {clock}");
                return lang.pick(&en, &zh).to_string();
            }
        }
    }
    if let [min, hour, dom, "*", dow] = fields.as_slice() {
        if let (Some(m), Some(h)) = (plain(min), plain(hour)) {
            let clock = format!("{h}:{m:02}");
            let words = match (*dom, *dow) {
                ("*", "*") => Some((format!("Every day {clock}"), format!("每天 {clock}"))),
                ("*", "1-5") => Some((format!("Weekdays {clock}"), format!("工作日 {clock}"))),
                ("*", "0,6" | "6,0") => Some((format!("Weekends {clock}"), format!("周末 {clock}"))),
                ("*", d) => plain(d).filter(|d| *d <= 7).map(|d| {
                    let d = (d % 7) as usize;
                    (format!("Every {} {clock}", WEEKDAYS_EN[d]), format!("每{} {clock}", WEEKDAYS_ZH[d]))
                }),
                (d, "*") => plain(d).filter(|d| (1..=31).contains(d)).map(|d| (format!("Monthly, day {d} {clock}"), format!("每月 {d} 号 {clock}"))),
                _ => None,
            };
            if let Some((en, zh)) = words {
                return lang.pick(&en, &zh).to_string();
            }
        }
    }
    format!("cron {}", j.cron)
}

/// One project task run.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ProjectRun {
    pub name: String,
    pub worktree: String,
    pub session: String,
    #[serde(default)]
    pub branch: String,
    pub started: f64,
    pub minutes: u32,
    /// The agent read as busy at least once: idle after that is the turn's end.
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub finished_at: f64,
    #[serde(default)]
    pub timed_out: bool,
    /// Its session was gone before the turn ended.
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub summary: Option<String>,
}

impl ProjectRun {
    pub fn to_json(&self) -> Value {
        json!({
            "started": self.started, "finished": self.finished,
            "finished_at": (self.finished_at > 0.0).then_some(self.finished_at),
            "ok": self.finished && !self.timed_out && !self.ended,
            "timed_out": self.timed_out, "worktree_path": self.worktree,
            "pane_session_key": self.session, "branch": self.branch, "summary": self.summary,
        })
    }
}

/// The agent's last reply, one paragraph, its suggestion line left out.
fn last_reply(rows: &[seahelm_core_messages::Message]) -> Option<String> {
    let text = rows.iter().rev().find(|m| m.kind == seahelm_core_messages::Kind::Assistant)?.text.clone()?;
    let kept: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("::seahelm-suggest::")).collect();
    let flat = kept.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    Some(if flat.chars().count() > SUMMARY_CHARS { format!("{}…", flat.chars().take(SUMMARY_CHARS).collect::<String>()) } else { flat })
}

/// The prompt a project task's agent starts on.
fn task_prompt(j: &Job, day: &str) -> String {
    format!(
        "{}\n\n(Scheduled task \"{}\", started by seahelm on {day}. Work through it on your own, then end your turn with a short summary of what you did and found.)",
        j.brief.trim(),
        j.name
    )
}

impl FirstMate {
    /// Start one firing of a schedule, whichever kind.
    pub(super) fn start_job(&mut self, j: &Job, now: f64) -> Result<(), String> {
        match j.kind {
            Kind::Research => self.start_research(j, now),
            Kind::Project => self.start_project(j, now),
        }
    }

    fn start_project(&mut self, j: &Job, now: f64) -> Result<(), String> {
        if !self.running || self.config.paused || self.any_quiet_hours(now) {
            return Err("First Mate is off, paused or in quiet hours".into());
        }
        if !j.enabled || !self.research.is_approved(j) {
            return Err("schedule has no standing approval".into());
        }
        if self.level(Action::StartAgent) == Level::Deny {
            return Err("start_agent is denied".into());
        }
        let runs = &self.research.project_runs;
        if self.research.project_starting.contains(&j.name) || runs.iter().any(|r| r.name == j.name && !r.finished) {
            return Err("the previous run is still going; firing skipped".into());
        }
        if self.research.project_starting.len() + runs.iter().filter(|r| !r.finished).count() >= MAX_PROJECT_RUNS {
            return Err("project task concurrency limit reached; firing skipped".into());
        }
        if super::usage_percent().is_some_and(|u| u >= j.budget.pause_above_usage) {
            return Err("schedule usage ceiling reached".into());
        }
        let repo = j.repo.clone().unwrap_or_default();
        if !Path::new(&repo).is_dir() {
            return Err(format!("project folder {repo} is not there"));
        }
        let params = json!({"repo_path": repo});
        if let Some(why) = self.budget_refusal(&params) {
            return Err(why);
        }
        let config = self.config_for(&repo)?;
        if config.autonomy(Action::StartAgent, None) == Level::Deny || self.quiet_now(config.settings.quiet_hours, now) {
            return Err("the project's rules refuse this run".into());
        }
        self.standing_research = true;
        let gate = self.gate(Action::StartAgent, "worktree.create", &params, now);
        self.standing_research = false;
        if gate != super::Gate::Allow {
            return Err("project task start refused by policy".into());
        }
        self.research.project_starting.insert(j.name.clone());
        let day = Local::at(now).day_key();
        let agent = j.agent.clone().unwrap_or_else(|| self.config.agent.raw().to_string());
        let params = json!({
            "repo_path": repo, "prompt": task_prompt(j, &day), "agent_type": agent,
            "branch_hint": format!("{}-{day}", j.name),
        });
        let (core, tx, name, minutes) = (self.core.clone(), self.tx.clone(), j.name.clone(), j.budget.max_minutes);
        std::thread::spawn(move || {
            let result = crate::actions::worktree_create_first_mate(&core, &params).map_err(|e| e.message).map(|result| {
                core.note_performed("worktree.create", &params, &result, super::observations::By::FirstMate, Some(&format!("schedule:{name}")), None, None);
                ProjectRun {
                    name: name.clone(),
                    worktree: result["worktree_path"].as_str().unwrap_or_default().into(),
                    session: result["pane_session_key"].as_str().unwrap_or_default().into(),
                    branch: result["branch"].as_str().unwrap_or_default().into(),
                    started: seahelm_core_types::now(),
                    minutes,
                    ..Default::default()
                }
            });
            let _ = tx.send(super::Msg::ProjectLaunched { name, result });
        });
        Ok(())
    }

    pub(super) fn project_launched(&mut self, name: String, result: Result<ProjectRun, String>, now: f64) {
        self.research.project_starting.remove(&name);
        match result {
            Ok(r) => {
                let mut entry = super::engine::Entry::new(now, "schedule.started", format!("Started project task {name} under the user's schedule in {}", r.worktree));
                entry.level = Some("schedule".into());
                entry.detail = Some(name);
                self.log(entry);
                self.research.project_runs.push(r);
            }
            Err(why) => {
                let l = self.config.language;
                self.core.first_mate_line(&format!("{} {name}: {why}", l.pick("Scheduled task did not start:", "定时任务启动失败：")));
                self.log(super::engine::Entry::new(now, "schedule.skipped", format!("{name}: {why}")));
            }
        }
        self.research.save(&self.dir);
    }

    /// Follow every running project task to its turn's end, its session's
    /// end or its deadline, and say how it went on a card.
    pub(super) fn project_tick(&mut self, now: f64) {
        let mut done = vec![];
        for r in self.research.project_runs.iter_mut().filter(|r| !r.finished) {
            let alive = seahelmd::client::connect(&r.session).is_ok();
            let status = self.core.pane_status(&r.session);
            if matches!(status, Some(AgentStatus::Running | AgentStatus::Waiting)) {
                r.busy = true;
            }
            let idle = matches!(status, Some(AgentStatus::Idle | AgentStatus::Exited));
            if !alive {
                r.ended = true;
            } else if idle && (r.busy || now - r.started >= NEVER_BUSY) {
            } else if now >= r.started + f64::from(r.minutes) * 60.0 {
                let _ = self.core.act("pane.send_keys", &json!({"pane_id": r.session, "keys": ["escape"]}));
                r.timed_out = true;
            } else {
                continue;
            }
            r.finished = true;
            r.finished_at = now;
            r.summary = last_reply(&self.core.messages_of(&r.session));
            done.push(r.clone());
        }
        for r in &done {
            self.raise_done(r, now);
        }
        // The newest three finished runs of each schedule are kept for the list.
        let mut kept = std::collections::BTreeMap::<String, usize>::new();
        self.research.project_runs.reverse();
        self.research.project_runs.retain(|r| {
            let n = kept.entry(r.name.clone()).or_default();
            *n += usize::from(r.finished);
            !r.finished || *n <= 3
        });
        self.research.project_runs.reverse();
        if !done.is_empty() {
            self.research.save(&self.dir);
        }
    }

    fn raise_done(&mut self, r: &ProjectRun, now: f64) {
        let l = self.config.language;
        let place = self.core.pane_label(&r.session).unwrap_or_else(|| r.worktree.clone());
        let summary = r.summary.clone().unwrap_or_else(|| l.pick("(no reply)", "（没有回复）").into());
        let message = if r.timed_out {
            l.pick(
                &format!("Scheduled task {} ran out of time ({} min) and was interrupted ({place}): {summary}", r.name, r.minutes),
                &format!("定时任务「{}」超时（{} 分钟），已中断（{place}）：{summary}", r.name, r.minutes),
            )
            .to_string()
        } else if r.ended {
            l.pick(&format!("Scheduled task {}: its session ended ({place}). {summary}", r.name), &format!("定时任务「{}」的会话已结束（{place}）。{summary}", r.name)).to_string()
        } else {
            l.pick(&format!("Scheduled task {} finished ({place}): {summary}", r.name), &format!("定时任务「{}」已完成（{place}）：{summary}", r.name)).to_string()
        };
        let payload = format!("schedule.done:{}:{}", r.name, r.started as i64);
        self.put_card(CardKind::Proposal, &payload, message, vec![l.pick("OK", "知道了").into()], budget::Class::Answering, now);
    }

    /// An agent's schedule, put to the user: it runs only once they enable it.
    pub(super) fn raise_confirm(&mut self, j: &Job, now: f64) {
        let l = self.config.language;
        let what = match j.kind {
            Kind::Research => l.pick("research", "调研").to_string(),
            Kind::Project => j.repo.as_deref().and_then(|r| Path::new(r).file_name()).and_then(|n| n.to_str()).unwrap_or("project").to_string(),
        };
        let when = when_text(j, l);
        let message = l
            .pick(
                &format!("An agent added a scheduled task \"{}\" ({what}, {when}): {}. Enable it?", j.name, j.brief.trim()),
                &format!("有 agent 添加了定时任务「{}」（{what}，{when}）：{}。要启用吗？", j.name, j.brief.trim()),
            )
            .to_string();
        let options = vec![l.pick("Enable", "启用").into(), l.pick("Discard", "不要").into()];
        self.put_card(CardKind::Proposal, &format!("schedule.confirm:{}", j.name), message, options, budget::Class::Answering, now);
    }

    /// The user's answer on a schedule card. False when the card is not one.
    pub(super) fn schedule_answer(&mut self, payload: &str, option: Option<&str>) -> bool {
        if payload.starts_with("schedule.done:") {
            return true;
        }
        let Some(name) = payload.strip_prefix("schedule.confirm:") else { return false };
        let Some(job) = self.research.take_proposal(name) else { return true };
        let enable = matches!(option, Some("choice:0" | "Enable" | "启用"));
        let result = if enable {
            let job = Job { enabled: true, ..job };
            self.research.approve(&job);
            super::research::put_entry(&self.dir, &job)
        } else {
            super::research::remove_unapproved_entry(&self.dir, name, &self.research)
        };
        if let Err(why) = result {
            self.core.first_mate_line(&format!("{}: {why}", self.config.language.pick("Could not update the schedule file", "无法更新定时任务文件")));
        }
        self.research.save(&self.dir);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_off_times_parse_and_refuse_days_that_are_not() {
        assert_eq!(parse_at("2026-12-10 15:00"), Some((2026, 12, 10, 15, 0)));
        assert_eq!(parse_at("2026-12-10T09:05"), Some((2026, 12, 10, 9, 5)));
        assert!(parse_at("2026-02-31 10:00").is_none());
        assert!(parse_at("2026-12-10 24:00").is_none());
        assert!(parse_at("tomorrow 3pm").is_none());
        let t = at_unix("2026-12-10 15:00").unwrap();
        let back = Local::at(t);
        assert_eq!((back.day, back.hour, back.minute), (10, 15, 0));
    }

    #[test]
    fn a_one_off_is_due_then_missed() {
        let t = at_unix("2026-12-10 15:00").unwrap();
        assert_eq!(at_due("2026-12-10 15:00", t - 60.0), AtDue::NotYet);
        assert_eq!(at_due("2026-12-10 15:00", t + 30.0), AtDue::Due);
        assert_eq!(at_due("2026-12-10 15:00", t + MISSED_AFTER + 1.0), AtDue::Missed);
    }

    fn cron(c: &str) -> Job {
        Job { name: "x".into(), cron: c.into(), brief: "b".into(), enabled: true, ..Default::default() }
    }

    #[test]
    fn common_crons_read_as_words_and_the_rest_as_cron() {
        assert_eq!(when_text(&cron("0 9 * * 1-5"), Lang::Zh), "工作日 9:00");
        assert_eq!(when_text(&cron("30 8 * * *"), Lang::En), "Every day 8:30");
        assert_eq!(when_text(&cron("0 9 * * 1"), Lang::Zh), "每周一 9:00");
        assert_eq!(when_text(&cron("0 9 * * 7"), Lang::En), "Every Sunday 9:00");
        assert_eq!(when_text(&cron("0 18 15 * *"), Lang::Zh), "每月 15 号 18:00");
        assert_eq!(when_text(&cron("0 9 9 12 *"), Lang::Zh), "每年 12 月 9 日 9:00");
        assert_eq!(when_text(&cron("30 7 1 3 *"), Lang::En), "Every year, Mar 1 7:30");
        assert_eq!(when_text(&cron("*/5 * * * *"), Lang::En), "cron */5 * * * *");
        let once = Job { cron: String::new(), at: Some("2026-12-10 15:00".into()), ..cron("") };
        assert_eq!(when_text(&once, Lang::Zh), "一次性，2026-12-10 15:00");
    }

    #[test]
    fn next_run_finds_the_next_matching_minute() {
        let now = at_unix("2026-12-09 10:00").unwrap();
        let next = next_run(&cron("0 9 * * *"), now).unwrap();
        let at = Local::at(next);
        assert_eq!((at.day, at.hour, at.minute), (10, 9, 0));
        let once = Job { cron: String::new(), at: Some("2026-12-09 12:00".into()), ..cron("") };
        assert_eq!(next_run(&once, now), at_unix("2026-12-09 12:00"));
    }

    #[test]
    fn a_project_task_needs_an_absolute_repo_and_research_has_none() {
        // Absolute on the platform running the test: `/tmp` is not on Windows.
        let repo = std::env::temp_dir().join("project").to_string_lossy().into_owned();
        let mut j = Job { kind: Kind::Project, repo: Some(repo), ..cron("0 9 * * *") };
        assert!(j.validate());
        j.repo = Some("relative".into());
        assert!(!j.validate());
        j.repo = None;
        assert!(!j.validate());
        let research = Job { repo: Some("/tmp".into()), ..cron("0 9 * * *") };
        assert!(!research.validate());
        let both = Job { at: Some("2026-12-10 15:00".into()), ..cron("0 9 * * *") };
        assert!(!both.validate(), "a schedule is a cron or a one-off, not both");
    }

    #[test]
    fn the_done_card_reads_the_last_reply_without_its_suggestion_line() {
        let mut row = seahelm_core_messages::Message::new("p", "p", seahelm_core_messages::Kind::Assistant, 1.0);
        row.text = Some("All tests pass.\n\n::seahelm-suggest:: merge | wait".into());
        assert_eq!(last_reply(&[row]).as_deref(), Some("All tests pass."));
    }
}
