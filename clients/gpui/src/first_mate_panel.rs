//! First Mate's floating panel, anchored above the bottom-left dock and
//! aligned with the macOS app's `OpenedSurfaceView`:
//!
//! - Top bar: "Seahelm", rate-limit usage readouts (`usage.summary`), Pin toggle,
//!   and Close button.
//! - Title row: `⎈ First Mate`, live activity dot/spinner and status word,
//!   `Turn on` (when off), `Stop` (while thinking), and the `To-do N` filter pill.
//! - Scrollable merged timeline (`message.snapshot` + `message.subscribe` for
//!   `seahelm-first-mate` merged with live `cards.list`):
//!     * `[seahelm event]` / `[seahelm]` headers with expandable raw payload
//!     * User bubbles (right-aligned)
//!     * Assistant replies folded to 3 lines (`More` / `Less`) with folded tool
//!       call counts (`Bash ×3 · Read`)
//!     * Live in-progress tool runs, thinking lines, sweep notes, daily briefs,
//!       and First Mate suggestion decision chips
//!     * Inline actionable cards (numbered options with descriptions, compact
//!       suggestion chips, `Open page ↗`, `×` dismiss, click body to jump to
//!       the raising pane) and 1-line summaries for answered/dismissed cards.
//! - Bottom composer: natural-language chat (`autopilot.say`), `/command`
//!   execution (`command.run`) with inline reply box, and `/ @ #` autocomplete.

use std::collections::{HashMap, HashSet};

use gpui::{
    deferred, div, percentage, prelude::*, px, svg, ClickEvent, Context, Entity, Focusable,
    FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, Rgba, ScrollHandle, SharedString,
    Subscription, Transformation, Window,
};

use super::{card_body, card_pane_tag, glyph, short_name, OneLine, Submit, Workspace, SPIN_STEPS};
use crate::assets::icon;
use crate::core_client::{
    self, Card, CommandButton, CommandOutcome, MessageStreamItem, TimelineMessage,
    FIRST_MATE_SESSION,
};
use crate::fleet;
use crate::notify;
use crate::platform;
use crate::text_input::{Submitted, TextInput};
use crate::theme;
use crate::tokens::{self, MONO, SYSTEM};
use crate::user_config;

pub const PANEL_W: f32 = 440.0;
pub const PANEL_MAX_H: f32 = 560.0;
pub const PANEL_MIN_H: f32 = 260.0;
const PANEL_LEFT: f32 = 12.0;
const PANEL_TOP_DOCKED: f32 = 46.0;
const PANEL_BOTTOM_DOCKED: f32 = 54.0;
const PANEL_BOTTOM_UNDOCKED: f32 = 14.0;
const REPLY_PREVIEW_LINES: usize = 3;
const REPLY_PREVIEW_CHARS: usize = 160;

const COMMAND_SPECS: &[(&str, &str)] = &[
    ("go", "Talk to a pane, worktree, or First Mate (/go #pane | @wt | mate)"),
    ("new", "Start a worktree with an agent on the task (/new [@repo] <task>)"),
    ("status", "The fleet, grouped by repo and worktree, with #handles"),
    ("show", "Read a pane's latest turn and reply (/show [#pane])"),
    ("notes", "Read or undo a project's First Mate notes (/notes [undo] @repo)"),
    ("help", "List commands or details for one (/help [command])"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    pub fn from_code(code: Option<&str>) -> Self {
        let raw = code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                user_config::read()
                    .get("first_mate_language")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            });
        match raw {
            Some(s) if s.to_ascii_lowercase().starts_with("zh") => Self::Zh,
            _ => Self::En,
        }
    }

    pub fn is_zh(self) -> bool {
        self == Self::Zh
    }

    pub(super) fn stop(self) -> &'static str {
        if self.is_zh() { "停止" } else { "Stop" }
    }

    pub(super) fn turn_on(self) -> &'static str {
        if self.is_zh() { "开启" } else { "Turn on" }
    }

    pub(super) fn retry(self) -> &'static str {
        if self.is_zh() { "重试" } else { "Retry" }
    }

    pub(super) fn more(self) -> &'static str {
        if self.is_zh() { "更多" } else { "More" }
    }

    pub(super) fn less(self) -> &'static str {
        if self.is_zh() { "收起" } else { "Less" }
    }

    pub(super) fn collapse(self) -> &'static str {
        if self.is_zh() { "收起" } else { "Collapse" }
    }

    pub(super) fn placeholder(self) -> &'static str {
        if self.is_zh() {
            "问问 First Mate — 输入 / 查看命令"
        } else {
            "Ask First Mate — / for a command"
        }
    }

    pub(super) fn nothing_said(self) -> &'static str {
        if self.is_zh() {
            "还没有消息。可以问 First Mate 任何问题，`/命令` 会直接运行。"
        } else {
            "Nothing said yet. Ask First Mate anything — a `/command` runs as one."
        }
    }

    pub(super) fn first_mate_off(self) -> &'static str {
        if self.is_zh() {
            "First Mate 尚未启用。点击上方「开启」或在 设置 ▸ First Mate 中打开。"
        } else {
            "First Mate is off. Use Turn on above, or Settings ▸ First Mate."
        }
    }

    pub(super) fn no_todos(self) -> &'static str {
        if self.is_zh() {
            "当前没有待处理的卡片。"
        } else {
            "No pending cards waiting on you."
        }
    }

    pub(super) fn send_failed(self) -> &'static str {
        if self.is_zh() {
            "First Mate 未收到消息——确认它正在运行。"
        } else {
            "First Mate did not get it — is it running?"
        }
    }

    pub(super) fn command_failed(self) -> &'static str {
        if self.is_zh() { "命令未能运行。" } else { "That command did not run." }
    }

    pub(super) fn stopped_with_error(self) -> &'static str {
        if self.is_zh() { "因错误而停止" } else { "Stopped with an error" }
    }

    pub(super) fn open_page(self) -> &'static str {
        if self.is_zh() { "打开页面 ↗" } else { "Open page ↗" }
    }

    pub(super) fn todo_count(self, n: usize) -> String {
        if self.is_zh() { format!("待办 {n}") } else { format!("To-do {n}") }
    }

    pub(super) fn more_suggestions(self, n: usize) -> String {
        if self.is_zh() { format!("更多建议（{n}）") } else { format!("More suggestions ({n})") }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuEntry {
    pub trigger: char,
    pub name: String,
    pub desc: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandReplyBox {
    pub text: String,
    pub is_error: bool,
    pub buttons: Vec<CommandButton>,
}

pub struct FirstMatePanel {
    pub open: bool,
    pub full_page: bool,
    pub pinned: bool,
    pub filtering_todos: bool,
    pub messages: Vec<TimelineMessage>,
    pub older_messages: Vec<TimelineMessage>,
    pub has_more_history: bool,
    pub loading_history: bool,
    pub expanded: HashSet<String>,
    pub expanded_tool_groups: HashSet<u64>,
    pub expanded_thinking: HashSet<String>,
    pub copied_code_key: Option<String>,
    pub composer: Entity<TextInput>,
    pub menu_items: Vec<MenuEntry>,
    pub menu_sel: usize,
    pub command_reply: Option<CommandReplyBox>,
    pub send_error: Option<String>,
    pub last_failed_draft: Option<String>,
    pub sending: bool,
    pub scroll: ScrollHandle,
    pub scroll_to_bottom_next: bool,
    pub full_scroll: ScrollHandle,
    pub full_scroll_bottom_next: bool,
    _subs: [Subscription; 2],
}

impl FirstMatePanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let lang = Lang::from_code(None);
        let composer = cx.new(|cx| TextInput::new(lang.placeholder(), cx));
        let sub_submit = cx.subscribe(&composer, |w, _, _: &Submitted, cx| {
            w.on_first_mate_composer_submit(cx);
        });
        let sub_change = cx.observe(&composer, |w, _, cx| {
            w.refresh_first_mate_menu(cx);
        });
        Self {
            open: false,
            full_page: false,
            pinned: false,
            filtering_todos: false,
            messages: Vec::new(),
            older_messages: Vec::new(),
            has_more_history: true,
            loading_history: false,
            expanded: HashSet::new(),
            expanded_tool_groups: HashSet::new(),
            expanded_thinking: HashSet::new(),
            copied_code_key: None,
            composer,
            menu_items: Vec::new(),
            menu_sel: 0,
            command_reply: None,
            send_error: None,
            last_failed_draft: None,
            sending: false,
            scroll: ScrollHandle::new(),
            scroll_to_bottom_next: false,
            full_scroll: ScrollHandle::new(),
            full_scroll_bottom_next: false,
            _subs: [sub_submit, sub_change],
        }
    }

    pub fn is_near_bottom(&self) -> bool {
        let max_h = f32::from(self.scroll.max_offset().y);
        if max_h <= 1.0 {
            return true;
        }
        let cur_y = -f32::from(self.scroll.offset().y);
        cur_y + 28.0 >= max_h
    }

    pub fn is_full_near_bottom(&self) -> bool {
        let max_h = f32::from(self.full_scroll.max_offset().y);
        if max_h <= 1.0 {
            return true;
        }
        let cur_y = -f32::from(self.full_scroll.offset().y);
        cur_y + 40.0 >= max_h
    }
}

// MARK: - Timeline Data Model & Projection

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventStyle {
    CiFailed,
    Merged,
    Scheduled,
    Outcome,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardState {
    Pending,
    Answered,
    Dismissed,
    Expired,
    Gone,
}

impl CardState {
    pub fn from_wire(s: Option<&str>) -> Self {
        match s.map(|v| v.to_ascii_lowercase()).as_deref() {
            Some("answered") => Self::Answered,
            Some("dismissed") => Self::Dismissed,
            Some("expired") => Self::Expired,
            Some("gone") => Self::Gone,
            _ => Self::Pending,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CardTimelineEntry {
    pub id: String,
    pub seq: u64,
    pub created_at: f64,
    pub updated_at: f64,
    pub card_kind: String,
    pub source_pane: String,
    pub source_label: String,
    pub text: String,
    pub options: Vec<String>,
    pub state: CardState,
    pub option: Option<String>,
    pub via: Option<String>,
}

impl CardTimelineEntry {
    pub fn effective_state(&self, live_card: Option<&Card>) -> CardState {
        if self.state == CardState::Pending && live_card.is_none() {
            CardState::Gone
        } else {
            self.state
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineItemKind {
    User(String),
    Assistant { text: String, tools: Option<String> },
    Thinking(String),
    Tools(String),
    Note(String),
    Brief(String),
    Decision(Vec<String>),
    Event { headline: String, full: String, style: EventStyle },
    Card(CardTimelineEntry),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineItem {
    pub id: String,
    pub ts: f64,
    pub kind: TimelineItemKind,
}

impl TimelineItem {
    pub fn starts_section(&self) -> bool {
        matches!(
            self.kind,
            TimelineItemKind::Event { .. }
                | TimelineItemKind::User(_)
                | TimelineItemKind::Brief(_)
                | TimelineItemKind::Card(_)
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DisplayRow {
    Item(TimelineItem),
    MoreSuggestions { id: String, items: Vec<TimelineItem> },
}

pub fn parse_event_text(text: &str) -> (String, EventStyle) {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines.first().copied().unwrap_or(text);
    let style = if first.starts_with("[seahelm event] ci.failed") {
        EventStyle::CiFailed
    } else if first.starts_with("[seahelm event] pr.merged") {
        EventStyle::Merged
    } else if first.starts_with("[seahelm event] schedule") {
        EventStyle::Scheduled
    } else if first.starts_with("[seahelm] ") {
        EventStyle::Outcome
    } else {
        EventStyle::Other
    };

    let headline = if let Some(header) = first.strip_prefix("[seahelm event] ") {
        let mut parts = header.splitn(2, " · rule ");
        let event = parts.next().unwrap_or(header);
        let rule = parts.next().unwrap_or("");
        let pr_num = extract_pr_number(&lines);
        let branch = extract_branch(&lines);
        match event {
            "ci.failed" => match (pr_num, branch) {
                (Some(n), _) => format!("CI failed · PR #{n}"),
                (None, Some(b)) => format!("CI failed · {b}"),
                _ => "CI failed".into(),
            },
            "pr.merged" => match (pr_num, branch) {
                (Some(n), _) => format!("PR #{n} merged"),
                (None, Some(b)) => format!("PR merged · {b}"),
                _ => "PR merged".into(),
            },
            "schedule" => {
                if rule.is_empty() {
                    "Scheduled run".into()
                } else {
                    format!("Scheduled · {rule}")
                }
            }
            _ => header.to_string(),
        }
    } else {
        first.strip_prefix("[seahelm] ").unwrap_or(first).to_string()
    };

    (headline, style)
}

fn extract_pr_number<'a>(lines: &[&'a str]) -> Option<&'a str> {
    let line = lines.iter().copied().find(|l| l.starts_with("PR: #"))?;
    let rest = &line["PR: #".len()..];
    let len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    (len > 0).then(|| &rest[..len])
}

fn extract_branch<'a>(lines: &[&'a str]) -> Option<&'a str> {
    let line = lines.iter().copied().find(|l| l.starts_with("worktree: ") && l.ends_with(')'))?;
    let pos = line.find("(branch ")?;
    let name = &line[pos + "(branch ".len()..line.len() - 1];
    (!name.is_empty()).then_some(name)
}

pub fn merge_card_entries(ordered: &[TimelineMessage]) -> Vec<CardTimelineEntry> {
    let mut groups: HashMap<String, Vec<&TimelineMessage>> = HashMap::new();
    let mut order_ids: Vec<String> = Vec::new();
    for m in ordered {
        if m.kind != "card" {
            continue;
        }
        let Some(id) = m.card_id.as_deref().filter(|id| !id.is_empty()) else { continue };
        if !groups.contains_key(id) {
            order_ids.push(id.to_string());
        }
        groups.entry(id.to_string()).or_default().push(m);
    }
    let mut out = Vec::new();
    for id in order_ids {
        let Some(rows) = groups.get(&id) else { continue };
        let first = rows[0];
        let latest = rows[rows.len() - 1];
        let src = first.source.as_ref().or(latest.source.as_ref());
        out.push(CardTimelineEntry {
            id,
            seq: first.seq,
            created_at: first.ts,
            updated_at: latest.ts,
            card_kind: first.card_kind.clone().unwrap_or_else(|| "card".into()),
            source_pane: src.map(|s| s.pane.clone()).unwrap_or_default(),
            source_label: src.map(|s| s.label.clone()).unwrap_or_default(),
            text: first.text.clone().unwrap_or_default(),
            options: if !first.options.is_empty() { first.options.clone() } else { latest.options.clone() },
            state: CardState::from_wire(latest.state.as_deref().or(first.state.as_deref())),
            option: latest.option.clone(),
            via: latest.via.clone(),
        });
    }
    out
}

pub fn build_timeline_items(
    messages: &[TimelineMessage],
    live_cards: &[Card],
    source_labels: &HashMap<String, String>,
) -> Vec<TimelineItem> {
    let mut ordered = messages.to_vec();
    ordered.sort_by_key(|m| m.seq);

    let mut card_entries = merge_card_entries(&ordered);
    let mut fm_decision_options: Vec<Vec<String>> = card_entries
        .iter()
        .filter(|e| e.source_pane == FIRST_MATE_SESSION || e.source_label == "First Mate")
        .map(|e| e.options.clone())
        .filter(|o| !o.is_empty())
        .collect();
    for c in live_cards {
        if c.pane_session_key == FIRST_MATE_SESSION {
            let opts = if !c.options.is_empty() { c.options.clone() } else { c.labels.clone() };
            if !opts.is_empty() {
                fm_decision_options.push(opts);
            }
        }
    }

    let known_ids: HashSet<String> = card_entries.iter().map(|e| e.id.clone()).collect();
    let mut next_seq = ordered.last().map(|m| m.seq).unwrap_or(0);
    let mut fallback: Vec<&Card> = live_cards.iter().filter(|c| !known_ids.contains(&c.id)).collect();
    fallback.sort_by(|a, b| {
        let ta = if a.created_at > 0.0 { a.created_at } else { a.fresh_at };
        let tb = if b.created_at > 0.0 { b.created_at } else { b.fresh_at };
        ta.total_cmp(&tb)
    });
    for card in fallback {
        next_seq += 1;
        let ts = if card.created_at > 0.0 { card.created_at } else { card.fresh_at };
        let is_fm = card.pane_session_key == FIRST_MATE_SESSION || card.is_first_mates();
        let source_label = if is_fm {
            "First Mate".into()
        } else if let Some(lbl) = source_labels.get(&card.id) {
            lbl.clone()
        } else if !card.branch.is_empty() {
            card.branch.clone()
        } else if !card.project.is_empty() {
            card.project.clone()
        } else {
            short_name(&card.worktree_path)
        };
        let opts = if !card.options.is_empty() { card.options.clone() } else { card.labels.clone() };
        card_entries.push(CardTimelineEntry {
            id: card.id.clone(),
            seq: next_seq,
            created_at: ts,
            updated_at: ts,
            card_kind: card.kind.clone(),
            source_pane: card.pane_session_key.clone(),
            source_label,
            text: card.message.clone(),
            options: opts,
            state: CardState::Pending,
            option: None,
            via: None,
        });
    }

    let mut by_first_seq: HashMap<u64, CardTimelineEntry> = HashMap::new();
    for entry in &card_entries {
        by_first_seq.entry(entry.seq).or_insert_with(|| entry.clone());
    }

    let mut inserted_cards: HashSet<String> = HashSet::new();
    let mut out: Vec<TimelineItem> = Vec::new();
    let mut run: Vec<(String, u32)> = Vec::new();
    let mut run_seq: u64 = 0;
    let mut run_ts: f64 = 0.0;
    let mut held: Option<TimelineItem> = None;

    let summarize_run = |run: &[(String, u32)]| -> Option<String> {
        if run.is_empty() {
            return None;
        }
        Some(
            run.iter()
                .map(|(tool, count)| if *count > 1 { format!("{tool} ×{count}") } else { tool.clone() })
                .collect::<Vec<_>>()
                .join(" · "),
        )
    };

    for m in &ordered {
        let text = m.text.as_deref().unwrap_or("").trim();
        match m.kind.as_str() {
            "card" => {
                if let Some(entry) = by_first_seq.get(&m.seq) {
                    if inserted_cards.insert(entry.id.clone()) {
                        out.push(TimelineItem {
                            id: format!("card:{}", entry.id),
                            ts: entry.created_at,
                            kind: TimelineItemKind::Card(entry.clone()),
                        });
                    }
                }
            }
            "tool" => {
                let Some(tool) = m.tool.as_deref().filter(|t| !t.is_empty()) else { continue };
                let count = m.count.max(1);
                if run.is_empty() {
                    run_seq = m.seq;
                    run_ts = m.ts;
                }
                if let Some((last_tool, last_count)) = run.last_mut().filter(|(t, _)| t == tool) {
                    let _ = last_tool;
                    *last_count += count;
                } else {
                    run.push((tool.to_string(), count));
                }
            }
            "user" if text.starts_with("[seahelm") => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                let (headline, style) = parse_event_text(text);
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Event { headline, full: text.to_string(), style },
                });
            }
            "user" if !text.is_empty() => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::User(text.to_string()),
                });
            }
            "assistant" if !text.is_empty() => {
                let tools = summarize_run(&run);
                run.clear();
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Assistant { text: text.to_string(), tools },
                });
                if let Some(h) = held.take() {
                    out.push(h);
                }
            }
            "thinking" if !text.is_empty() => {
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Thinking(text.to_string()),
                });
            }
            "note" if !text.is_empty() => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Note(text.to_string()),
                });
            }
            "brief" if !text.is_empty() => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Brief(text.to_string()),
                });
            }
            "decision" if !text.is_empty() => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                let opts = if !m.options.is_empty() {
                    m.options.clone()
                } else {
                    text.split(" · ").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
                };
                if fm_decision_options.contains(&opts) {
                    continue;
                }
                if opts.len() > 1 {
                    held = Some(TimelineItem {
                        id: format!("event:{}", m.seq),
                        ts: m.ts,
                        kind: TimelineItemKind::Decision(opts),
                    });
                } else {
                    out.push(TimelineItem {
                        id: format!("event:{}", m.seq),
                        ts: m.ts,
                        kind: TimelineItemKind::Note(text.to_string()),
                    });
                }
            }
            "status" if m.status.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("error")) => {
                run.clear();
                if let Some(h) = held.take() {
                    out.push(h);
                }
                out.push(TimelineItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: TimelineItemKind::Note("Stopped with an error".into()),
                });
            }
            _ => {}
        }
    }

    if let Some(summary) = summarize_run(&run) {
        out.push(TimelineItem {
            id: format!("tools:{run_seq}"),
            ts: run_ts,
            kind: TimelineItemKind::Tools(summary),
        });
    }
    if let Some(h) = held.take() {
        out.push(h);
    }
    for entry in card_entries {
        if !inserted_cards.contains(&entry.id) {
            out.push(TimelineItem {
                id: format!("card:{}", entry.id),
                ts: entry.created_at,
                kind: TimelineItemKind::Card(entry),
            });
        }
    }

    // Keep only the latest standalone decision chip row, as on macOS.
    if let Some(last_idx) = out.iter().rposition(|i| matches!(i.kind, TimelineItemKind::Decision(_))) {
        let mut idx = 0;
        out.retain(|item| {
            let keep = !matches!(item.kind, TimelineItemKind::Decision(_)) || idx == last_idx;
            idx += 1;
            keep
        });
    }

    out
}

pub fn build_display_rows(
    items: &[TimelineItem],
    filtering_todos: bool,
    live_cards: &[Card],
) -> Vec<DisplayRow> {
    let live_by_id: HashMap<&str, &Card> = live_cards.iter().map(|c| (c.id.as_str(), c)).collect();

    if filtering_todos {
        return items
            .iter()
            .filter(|item| match &item.kind {
                TimelineItemKind::Card(entry) => {
                    let live = live_by_id.get(entry.id.as_str()).copied();
                    entry.effective_state(live) == CardState::Pending
                }
                _ => false,
            })
            .cloned()
            .map(DisplayRow::Item)
            .collect();
    }

    // Non-pending suggestion cards are omitted (matching OpenedSurfaceView.timelineRows).
    let active: Vec<TimelineItem> = items
        .iter()
        .filter(|item| match &item.kind {
            TimelineItemKind::Card(entry) if entry.card_kind == "suggestion" => {
                entry.effective_state(live_by_id.get(entry.id.as_str()).copied()) == CardState::Pending
            }
            _ => true,
        })
        .cloned()
        .collect();

    let suggestion_ids: Vec<String> = active
        .iter()
        .filter_map(|item| match &item.kind {
            TimelineItemKind::Card(entry) if entry.card_kind == "suggestion" => Some(item.id.clone()),
            _ => None,
        })
        .collect();

    let keep_recent = 3usize;
    let older_set: HashSet<String> = if suggestion_ids.len() > keep_recent {
        suggestion_ids[..suggestion_ids.len() - keep_recent].iter().cloned().collect()
    } else {
        HashSet::new()
    };

    if older_set.is_empty() {
        return active.into_iter().map(DisplayRow::Item).collect();
    }

    let older_items: Vec<TimelineItem> = active.iter().filter(|i| older_set.contains(&i.id)).cloned().collect();
    let group_id = format!("more-suggestions:{}", older_items.first().map(|i| i.id.as_str()).unwrap_or("0"));
    let mut out = Vec::new();
    let mut inserted = false;
    for item in active {
        if older_set.contains(&item.id) {
            if !inserted {
                out.push(DisplayRow::MoreSuggestions { id: group_id.clone(), items: older_items.clone() });
                inserted = true;
            }
            continue;
        }
        out.push(DisplayRow::Item(item));
    }
    out
}

pub fn card_summary_line(entry: &CardTimelineEntry, state: CardState, now: f64, lang: Lang) -> String {
    let text = entry.text.trim();
    let stamp = if entry.updated_at > 0.0 && now >= entry.updated_at {
        fleet::relative_age((now - entry.updated_at).max(0.0))
    } else {
        String::new()
    };
    let body = match state {
        CardState::Answered => {
            let opt = entry.option.as_deref().unwrap_or(if lang.is_zh() { "已选择" } else { "answered" });
            if let Some(via) = entry.via.as_deref().filter(|v| !v.is_empty()) {
                let ch = if via.eq_ignore_ascii_case("telegram") { "Telegram" } else { via };
                if lang.is_zh() {
                    format!("✓ 在 {ch} 选择了「{opt}」：{text}")
                } else {
                    format!("✓ Chose {opt} on {ch}: {text}")
                }
            } else if lang.is_zh() {
                format!("✓ 你选择了「{opt}」：{text}")
            } else {
                format!("✓ You chose {opt}: {text}")
            }
        }
        other => {
            let source = if entry.source_label.is_empty() { "First Mate" } else { &entry.source_label };
            let word = match other {
                CardState::Dismissed => if lang.is_zh() { "已忽略" } else { "dismissed" },
                CardState::Expired => if lang.is_zh() { "已过期" } else { "expired" },
                _ => if lang.is_zh() { "已结束" } else { "no longer waiting" },
            };
            if lang.is_zh() {
                format!("· {source}：{text}（{word}）")
            } else {
                format!("· {source}: {text} ({word})")
            }
        }
    };
    if stamp.is_empty() { body } else { format!("{body} · {stamp}") }
}

pub fn preview_text(text: &str) -> (String, bool) {
    let non_empty: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let joined = non_empty.join("\n");
    let is_long = non_empty.len() > REPLY_PREVIEW_LINES
        || joined.chars().count() > REPLY_PREVIEW_CHARS
        || non_empty.len() != text.lines().count();
    if !is_long {
        return (text.trim().to_string(), false);
    }
    let mut preview: String = non_empty
        .iter()
        .take(REPLY_PREVIEW_LINES)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    if preview.chars().count() > REPLY_PREVIEW_CHARS {
        preview = preview.chars().take(REPLY_PREVIEW_CHARS).collect::<String>() + "…";
    }
    (preview, true)
}

// MARK: - `/ @ #` Autocomplete Helpers

pub fn trailing_token(text: &str) -> Option<(char, String, String)> {
    if text.is_empty() || text.ends_with(char::is_whitespace) {
        return None;
    }
    let token = text.rsplit(char::is_whitespace).next().unwrap_or(text);
    let first = token.chars().next()?;
    if !matches!(first, '/' | '@' | '#') {
        return None;
    }
    // `//cmd` forwards to the agent; don't pop Seahelm's `/` menu on `//`.
    if first == '/' && token.starts_with("//") {
        return None;
    }
    let query = token[first.len_utf8()..].to_ascii_lowercase();
    Some((first, query, token.to_string()))
}

pub fn apply_token_completion(draft: &str, token: &str, trigger: char, name: &str) -> String {
    let prefix_len = draft.len().saturating_sub(token.len());
    format!("{}{trigger}{name} ", &draft[..prefix_len])
}

pub fn panel_height(window_h: f32) -> f32 {
    let max_fit = (window_h - 96.0).max(200.0);
    max_fit.min(PANEL_MAX_H).max(PANEL_MIN_H.min(max_fit))
}

// MARK: - Workspace Integration & Rendering

impl Workspace {
    pub(super) fn listen_first_mate_messages(cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        core_client::subscribe_first_mate_messages(tx);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(item) = rx.next().await {
                match item {
                    MessageStreamItem::Connected => {
                        let msgs = cx.background_executor().spawn(async { core_client::first_mate_messages() }).await;
                        let alive = this
                            .update(cx, |w, cx| {
                                let was_bottom = w.first_mate_panel.is_near_bottom();
                                let was_full_bottom = w.first_mate_panel.is_full_near_bottom();
                                w.first_mate_panel.messages = msgs;
                                if w.first_mate_panel.open && was_bottom {
                                    w.first_mate_panel.scroll_to_bottom_next = true;
                                }
                                if w.first_mate_panel.full_page && was_full_bottom {
                                    w.first_mate_panel.full_scroll_bottom_next = true;
                                }
                                cx.notify();
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                    MessageStreamItem::Message(msg) => {
                        let alive = this
                            .update(cx, |w, cx| {
                                let was_bottom = w.first_mate_panel.is_near_bottom();
                                let was_full_bottom = w.first_mate_panel.is_full_near_bottom();
                                if let Some(existing) = w.first_mate_panel.messages.iter_mut().find(|m| m.seq == msg.seq) {
                                    *existing = msg;
                                } else {
                                    w.first_mate_panel.messages.push(msg);
                                }
                                if w.first_mate_panel.open && was_bottom {
                                    w.first_mate_panel.scroll_to_bottom_next = true;
                                }
                                if w.first_mate_panel.full_page && was_full_bottom {
                                    w.first_mate_panel.full_scroll_bottom_next = true;
                                }
                                cx.notify();
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn first_mate_lang(&self) -> Lang {
        Lang::from_code(self.first_mate.as_ref().and_then(|f| f.language.as_deref()))
    }

    pub(super) fn sync_first_mate_placeholder(&self, cx: &mut Context<Self>) {
        let placeholder = self.first_mate_lang().placeholder();
        self.first_mate_panel.composer.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
        });
    }

    pub(super) fn open_first_mate_panel(&mut self, prefill: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.first_mate_panel.open;
        self.first_mate_panel.open = true;
        self.first_mate_panel.scroll_to_bottom_next = true;
        self.sync_first_mate_placeholder(cx);
        if let Some(text) = prefill {
            self.first_mate_panel.composer.update(cx, |input, cx| input.set_text(text, cx));
        }
        let focus = self.first_mate_panel.composer.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if !was_open {
            notify::log("first_mate.open", serde_json::json!({}));
        }
        self.refresh_first_mate_snapshot(cx);
        cx.notify();
    }

    pub(super) fn close_first_mate_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.first_mate_panel.open {
            return;
        }
        self.first_mate_panel.open = false;
        self.first_mate_panel.menu_items.clear();
        notify::log("first_mate.close", serde_json::json!({}));
        self.refocus_terminal(window, cx);
        cx.notify();
    }

    pub(super) fn refresh_first_mate_snapshot(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (msgs, fm) = cx
                .background_executor()
                .spawn(async { (core_client::first_mate_messages(), core_client::first_mate()) })
                .await;
            let _ = this.update(cx, |w, cx| {
                let was_bottom = w.first_mate_panel.is_near_bottom();
                let was_full_bottom = w.first_mate_panel.is_full_near_bottom();
                if !msgs.is_empty() || w.first_mate_panel.messages.is_empty() {
                    w.first_mate_panel.messages = msgs;
                }
                if fm.is_some() {
                    w.first_mate = fm;
                }
                w.sync_first_mate_placeholder(cx);
                if was_bottom {
                    w.first_mate_panel.scroll_to_bottom_next = true;
                }
                if was_full_bottom {
                    w.first_mate_panel.full_scroll_bottom_next = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_first_mate_menu(&mut self, cx: &mut Context<Self>) {
        let draft = self.first_mate_panel.composer.read(cx).text().to_string();
        let Some((trigger, query, _)) = trailing_token(&draft) else {
            if !self.first_mate_panel.menu_items.is_empty() {
                self.first_mate_panel.menu_items.clear();
                self.first_mate_panel.menu_sel = 0;
                cx.notify();
            }
            return;
        };
        let pool = self.build_helm_menu_pool(trigger);
        let limit = if self.first_mate_panel.full_page { 8 } else { 6 };
        let filtered: Vec<MenuEntry> = pool
            .into_iter()
            .filter(|item| query.is_empty() || item.name.to_ascii_lowercase().contains(&query))
            .take(limit)
            .collect();
        self.first_mate_panel.menu_items = filtered;
        if self.first_mate_panel.menu_items.is_empty() {
            self.first_mate_panel.menu_sel = 0;
        } else {
            self.first_mate_panel.menu_sel = self.first_mate_panel.menu_sel.min(self.first_mate_panel.menu_items.len() - 1);
        }
        cx.notify();
    }

    fn build_helm_menu_pool(&self, trigger: char) -> Vec<MenuEntry> {
        match trigger {
            '/' => COMMAND_SPECS
                .iter()
                .map(|(name, desc)| MenuEntry { trigger: '/', name: (*name).into(), desc: (*desc).into() })
                .collect(),
            '@' => {
                let mut out = Vec::new();
                let doc_entries: Vec<MenuEntry> =
                    super::first_mate_chat::list_markdown_files(&super::first_mate_chat::first_mate_dir())
                        .into_iter()
                        .map(|rel| MenuEntry {
                            trigger: '@',
                            name: rel,
                            desc: "first-mate doc".into(),
                        })
                        .collect();
                if self.first_mate_panel.full_page {
                    out.extend(doc_entries.iter().cloned());
                }
                let mut seen_repos = HashSet::new();
                for g in &self.fleet.groups {
                    if !g.path.is_empty() && seen_repos.insert(g.title.clone()) {
                        out.push(MenuEntry {
                            trigger: '@',
                            name: g.title.clone(),
                            desc: format!("repo · {}", g.path),
                        });
                    }
                }
                let mut seen_wt = HashSet::new();
                for item in self.fleet.groups.iter().flat_map(|g| g.items.iter()) {
                    let branch = if !item.branch.is_empty() {
                        item.branch.clone()
                    } else {
                        short_name(&item.worktree_path)
                    };
                    let label = if !item.repository.is_empty() && seen_repos.len() > 1 {
                        format!("{}/{branch}", item.repository)
                    } else {
                        branch
                    };
                    if !label.is_empty() && seen_wt.insert(label.clone()) {
                        out.push(MenuEntry {
                            trigger: '@',
                            name: label,
                            desc: format!("worktree · {}", item.repository),
                        });
                    }
                }
                if !self.first_mate_panel.full_page {
                    out.extend(doc_entries);
                }
                out
            }
            '#' => {
                let mut handles: Vec<(u64, String)> = self
                    .pane_facts
                    .iter()
                    .filter_map(|(session, facts)| {
                        if session == FIRST_MATE_SESSION {
                            return None;
                        }
                        let h = facts.handle?;
                        let title = facts
                            .custom_title
                            .as_deref()
                            .or(facts.display_title.as_deref())
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                            .unwrap_or(session.as_str());
                        let agent = if facts.agent.is_empty() { "" } else { &facts.agent };
                        let desc = if agent.is_empty() {
                            title.to_string()
                        } else {
                            format!("{agent} · {title}")
                        };
                        Some((h, desc))
                    })
                    .collect();
                handles.sort_by_key(|(h, _)| *h);
                handles
                    .into_iter()
                    .map(|(h, desc)| MenuEntry { trigger: '#', name: h.to_string(), desc })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn accept_first_mate_menu_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if self.first_mate_panel.menu_items.is_empty() {
            return false;
        }
        let sel = self.first_mate_panel.menu_sel.min(self.first_mate_panel.menu_items.len() - 1);
        let entry = self.first_mate_panel.menu_items[sel].clone();
        let draft = self.first_mate_panel.composer.read(cx).text().to_string();
        let Some((trigger, _, token)) = trailing_token(&draft) else {
            self.first_mate_panel.menu_items.clear();
            return false;
        };
        let next = apply_token_completion(&draft, &token, trigger, &entry.name);
        self.first_mate_panel.menu_items.clear();
        self.first_mate_panel.menu_sel = 0;
        self.first_mate_panel.composer.update(cx, |input, cx| input.set_text(&next, cx));
        cx.notify();
        true
    }

    pub(super) fn on_first_mate_panel_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_mate_panel.composer.read(cx).has_marked_text() {
            return;
        }
        let key = e.keystroke.key.as_str();
        let no_mods = !e.keystroke.modifiers.control
            && !e.keystroke.modifiers.alt
            && !e.keystroke.modifiers.platform
            && !e.keystroke.modifiers.function;

        if key == "escape" && no_mods {
            cx.stop_propagation();
            if !self.first_mate_panel.menu_items.is_empty() {
                self.first_mate_panel.menu_items.clear();
                cx.notify();
            } else if self.first_mate_panel.command_reply.is_some() {
                self.first_mate_panel.command_reply = None;
                cx.notify();
            } else {
                self.close_first_mate_panel(window, cx);
            }
            return;
        }

        if !self.first_mate_panel.menu_items.is_empty() && no_mods {
            match key {
                "up" => {
                    cx.stop_propagation();
                    self.first_mate_panel.menu_sel = self.first_mate_panel.menu_sel.saturating_sub(1);
                    cx.notify();
                }
                "down" => {
                    cx.stop_propagation();
                    let max = self.first_mate_panel.menu_items.len().saturating_sub(1);
                    self.first_mate_panel.menu_sel = (self.first_mate_panel.menu_sel + 1).min(max);
                    cx.notify();
                }
                "tab" | "enter" => {
                    if !e.keystroke.modifiers.shift {
                        cx.stop_propagation();
                        self.accept_first_mate_menu_selection(cx);
                    }
                }
                _ => {}
            }
        }
    }

    fn on_first_mate_composer_submit(&mut self, cx: &mut Context<Self>) {
        if self.accept_first_mate_menu_selection(cx) {
            return;
        }
        let text = self.first_mate_panel.composer.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.submit_first_mate_line(text, cx);
    }

    fn submit_first_mate_line(&mut self, text: String, cx: &mut Context<Self>) {
        if self.first_mate_panel.sending {
            return;
        }
        let lang = self.first_mate_lang();
        let fm_running = self.first_mate.as_ref().is_some_and(|f| f.enabled);

        if text.starts_with('/') {
            self.first_mate_panel.sending = true;
            self.first_mate_panel.send_error = None;
            self.first_mate_panel.last_failed_draft = None;
            self.first_mate_panel.command_reply = None;
            self.first_mate_panel.composer.update(cx, |input, cx| input.set_text("", cx));
            let bound = self.focused_session();
            cx.notify();
            cx.spawn(async move |this, cx| {
                let cmd = text.clone();
                let bound_key = bound.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { core_client::run_command_line(&cmd, fm_running, bound_key.as_deref()) })
                    .await;
                let _ = this.update(cx, |w, cx| {
                    w.first_mate_panel.sending = false;
                    match res {
                        Ok(outcome) => w.apply_command_outcome(outcome, cx),
                        Err(err) => {
                            w.first_mate_panel.command_reply = Some(CommandReplyBox {
                                text: if err.trim().is_empty() { lang.command_failed().into() } else { err },
                                is_error: true,
                                buttons: Vec::new(),
                            });
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        if !fm_running {
            self.first_mate_panel.send_error = Some(lang.send_failed().into());
            self.first_mate_panel.last_failed_draft = Some(text);
            cx.notify();
            return;
        }

        self.first_mate_panel.sending = true;
        self.first_mate_panel.send_error = None;
        self.first_mate_panel.last_failed_draft = None;
        self.first_mate_panel.scroll_to_bottom_next = true;
        self.first_mate_panel.full_scroll_bottom_next = true;
        self.first_mate_panel.composer.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let msg = text.clone();
            let res = cx.background_executor().spawn(async move { core_client::say_to_first_mate(&msg) }).await;
            let _ = this.update(cx, |w, cx| {
                w.first_mate_panel.sending = false;
                match res {
                    Ok(()) => {
                        w.first_mate_panel.scroll_to_bottom_next = true;
                        w.first_mate_panel.full_scroll_bottom_next = true;
                        w.refresh_first_mate_snapshot(cx);
                    }
                    Err(err) => {
                        if w.first_mate_panel.composer.read(cx).text().trim().is_empty() {
                            w.first_mate_panel.composer.update(cx, |input, cx| input.set_text(&text, cx));
                        }
                        w.first_mate_panel.last_failed_draft = Some(text);
                        w.first_mate_panel.send_error = Some(if err.trim().is_empty() {
                            lang.send_failed().into()
                        } else {
                            err
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_command_outcome(&mut self, outcome: CommandOutcome, cx: &mut Context<Self>) {
        if let Some(path) = outcome.select_worktree {
            self.open_worktree(path, cx);
        }
        if let Some(prompt) = outcome.first_mate_prompt {
            cx.background_executor()
                .spawn(async move {
                    let _ = core_client::say_to_first_mate(&prompt);
                })
                .detach();
        }
        if !outcome.text.trim().is_empty() || !outcome.buttons.is_empty() {
            self.first_mate_panel.command_reply = Some(CommandReplyBox {
                text: outcome.text,
                is_error: outcome.is_error,
                buttons: outcome.buttons,
            });
        }
        self.refresh_first_mate_snapshot(cx);
    }

    pub(super) fn turn_on_first_mate(&mut self, cx: &mut Context<Self>) {
        notify::log("first_mate.turn_on", serde_json::json!({}));
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async { core_client::turn_on_first_mate() }).await;
            let fm = cx.background_executor().spawn(async { core_client::first_mate() }).await;
            let _ = this.update(cx, |w, cx| {
                if let Err(err) = res {
                    w.first_mate_panel.send_error = Some(err);
                } else {
                    w.first_mate_panel.send_error = None;
                }
                if fm.is_some() {
                    w.first_mate = fm;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn stop_first_mate(&mut self, cx: &mut Context<Self>) {
        notify::log("first_mate.stop", serde_json::json!({}));
        cx.spawn(async move |this, cx| {
            let _ = cx.background_executor().spawn(async { core_client::interrupt_first_mate() }).await;
            let fm = cx.background_executor().spawn(async { core_client::first_mate() }).await;
            let _ = this.update(cx, |w, cx| {
                if fm.is_some() {
                    w.first_mate = fm;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal_card_from_panel(
        &mut self,
        worktree_path: String,
        pane_session_key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if worktree_path.is_empty() && (pane_session_key.is_empty() || pane_session_key == FIRST_MATE_SESSION) {
            return;
        }
        let Some((worktree_id, leaf)) = self.find_card_pane_target(&worktree_path, &pane_session_key) else {
            return;
        };
        if !self.first_mate_panel.pinned {
            self.first_mate_panel.open = false;
            self.first_mate_panel.menu_items.clear();
            notify::log("first_mate.close", serde_json::json!({"reason": "card_reveal"}));
        }
        self.first_mate_panel.full_page = false;
        self.browser_maximized = false;
        if let Some(target_leaf) = leaf {
            if self.zoomed_leaf(&worktree_id).is_some_and(|z| z != target_leaf) {
                self.zoomed = None;
            }
            let panes = self.panes.entry(worktree_id.clone()).or_default();
            panes.asleep.remove(&target_leaf);
            if panes.tree.leaves().contains(&target_leaf) && panes.tree.focused != target_leaf {
                panes.tree.focused = target_leaf;
                self.save_layouts();
            }
        }
        self.select(worktree_id.clone(), window, cx);
        if let Some(target_leaf) = leaf {
            self.focus_leaf(&worktree_id, target_leaf, window, cx);
        }
        cx.notify();
    }

    fn find_card_pane_target(&self, worktree_path: &str, pane_session_key: &str) -> Option<(String, Option<super::LeafId>)> {
        let want_pane = pane_session_key.trim();
        if !want_pane.is_empty() && want_pane != FIRST_MATE_SESSION {
            for (id, p) in &self.panes {
                if self.fleet.find(id).is_none() {
                    continue;
                }
                for leaf in p.tree.leaves() {
                    if super::pane_session(id, leaf) == want_pane {
                        return Some((id.clone(), Some(leaf)));
                    }
                }
            }
            for item in self.fleet.groups.iter().flat_map(|g| g.items.iter()) {
                if super::pane_session(&item.id, 0) == want_pane {
                    return Some((item.id.clone(), Some(0)));
                }
            }
        }
        let norm = |p: &str| {
            p.trim()
                .trim_start_matches(r"\\?\")
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_ascii_lowercase()
        };
        let want_wt = norm(worktree_path);
        if want_wt.is_empty() {
            return None;
        }
        let item = self
            .fleet
            .groups
            .iter()
            .flat_map(|g| g.items.iter())
            .find(|i| norm(&i.worktree_path) == want_wt || norm(&i.id) == want_wt)?;
        let leaf = if want_pane.is_empty() {
            None
        } else {
            self.panes
                .get(&item.id)
                .and_then(|p| p.tree.leaves().into_iter().find(|&l| super::pane_session(&item.id, l) == want_pane))
                .or_else(|| (super::pane_session(&item.id, 0) == want_pane).then_some(0))
        };
        Some((item.id.clone(), leaf))
    }

    fn open_page_from_panel(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        notify::log("card.open_page", serde_json::json!({"id": id, "from": "first_mate_panel"}));
        let unpinned = !self.first_mate_panel.pinned;
        if unpinned {
            self.refocus_terminal(window, cx);
        }
        cx.spawn(async move |this, cx| {
            let base = cx.background_executor().spawn(async { crate::gateway_client::web_url() }).await;
            let _ = this.update(cx, |w, cx| {
                match base {
                    Some(base) => {
                        w.card_submits.remove(&id);
                        cx.open_url(&crate::gateway_client::card_url(&base, &id));
                        if unpinned {
                            w.first_mate_panel.open = false;
                            w.first_mate_panel.menu_items.clear();
                        }
                    }
                    None => {
                        w.card_submits.insert(id, Submit::Failed("seahelm-web is not on (Settings ▸ Pairing)".into()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_expanded(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.first_mate_panel.expanded.remove(&id) {
            self.first_mate_panel.expanded.insert(id);
        }
        cx.notify();
    }

    // MARK: - Top-Left Header Pill (Windows / Linux)

    /// Compact Dynamic-Island-style First Mate entry placed in the top-left of
    /// `sidebar_header` on Windows/Linux (where window caption buttons live on
    /// the top-right, leaving the top-left slot open).
    pub(super) fn first_mate_header_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, colour) = self.first_mate_status();
        let open = self.first_mate_panel.open || self.first_mate_panel.full_page;
        let pinned = self.first_mate_panel.pinned;
        let waiting_cards = self.cards.iter().filter(|c| c.needs_user()).count();
        let offer_cards = self.cards.iter().filter(|c| c.is_offer()).count();
        let thinking = self.first_mate.as_ref().is_some_and(|f| f.enabled && f.activity == "thinking");
        let wants_you = waiting_cards > 0
            || self.first_mate.as_ref().is_some_and(|f| f.enabled && f.activity == "needs you");

        let border = if open {
            tokens::alpha(tokens::accent(), 0.55)
        } else if wants_you {
            tokens::alpha(tokens::attention(), 0.45)
        } else {
            tokens::alpha(tokens::accent(), 0.22)
        };
        let bg = if open {
            tokens::alpha(tokens::accent(), 0.14)
        } else if wants_you {
            tokens::alpha(tokens::attention(), 0.10)
        } else {
            tokens::alpha(tokens::accent(), 0.06)
        };

        let indicator = if thinking {
            svg()
                .path(icon("spinner-arc"))
                .size(px(9.))
                .flex_none()
                .text_color(tokens::running())
                .with_transformation(Transformation::rotate(percentage(self.spin_phase as f32 / SPIN_STEPS as f32)))
                .into_any_element()
        } else {
            div().size(px(6.)).rounded_full().flex_none().bg(colour).into_any_element()
        };

        div()
            .id("first-mate-dock")
            .occlude()
            .min_w_0()
            .ml(px(8.))
            .mr(px(4.))
            .h(px(26.))
            .px(px(9.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(bg)
            .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.14)))
            .cursor_pointer()
            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_first_mate_chat(window, cx)))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.))
            .overflow_hidden()
            .child(indicator)
            .child(
                div()
                    .min_w_0()
                    .one_line()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if open { tokens::ink() } else { tokens::ink_dim() })
                    .child("First Mate"),
            )
            .when(self.gateway_silent, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(tokens::alpha(tokens::attention(), 0.16))
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::attention())
                        .child("GW"),
                )
            })
            .when(waiting_cards > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .h(px(16.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(tokens::alpha(tokens::attention(), 0.22))
                        .border_1()
                        .border_color(tokens::alpha(tokens::attention(), 0.45))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tokens::attention())
                        .child(waiting_cards.to_string()),
                )
            })
            .when(waiting_cards == 0 && offer_cards > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .h(px(16.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(tokens::alpha(tokens::accent(), 0.16))
                        .border_1()
                        .border_color(tokens::alpha(tokens::accent(), 0.38))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::accent())
                        .child(offer_cards.to_string()),
                )
            })
            .when(open && pinned, |d| d.child(glyph("pin", 9., tokens::accent())))
    }

    // MARK: - Compact Bottom-Left Dock (`MACOS-SPEC.md §5`)

    /// Compact single-line bottom-left dock: `⎈ First Mate · status` on the
    /// left, actionable waiting card count pill and chevron/pin on the right.
    pub(super) fn first_mate_dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, colour) = self.first_mate_status();
        let open = self.first_mate_panel.open || self.first_mate_panel.full_page;
        let pinned = self.first_mate_panel.pinned;
        let waiting_cards = self.cards.iter().filter(|c| c.needs_user()).count();
        let offer_cards = self.cards.iter().filter(|c| c.is_offer()).count();
        let thinking = self.first_mate.as_ref().is_some_and(|f| f.enabled && f.activity == "thinking");
        let wants_you = waiting_cards > 0
            || self.first_mate.as_ref().is_some_and(|f| f.enabled && f.activity == "needs you");

        let border = if open {
            tokens::alpha(tokens::accent(), 0.55)
        } else if wants_you {
            tokens::alpha(tokens::attention(), 0.45)
        } else {
            tokens::alpha(tokens::accent(), 0.18)
        };
        let bg = if open {
            tokens::alpha(tokens::accent(), 0.12)
        } else if wants_you {
            tokens::alpha(tokens::attention(), 0.08)
        } else {
            tokens::alpha(tokens::accent(), 0.04)
        };

        let indicator = if thinking {
            svg()
                .path(icon("spinner-arc"))
                .size(px(9.))
                .flex_none()
                .text_color(tokens::running())
                .with_transformation(Transformation::rotate(percentage(self.spin_phase as f32 / SPIN_STEPS as f32)))
                .into_any_element()
        } else {
            div().size(px(6.)).rounded_full().flex_none().bg(colour).into_any_element()
        };

        let has_update = self.updater.read(cx).banner_visible();
        div()
            .id("first-mate-dock")
            .flex_none()
            .mt(px(6.))
            .mb(px(if has_update { 6. } else { 10. }))
            .mx(px(12.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.10)))
            .cursor_pointer()
            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_first_mate_chat(window, cx)))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(glyph("ship-wheel", 12., if wants_you && !open { tokens::attention() } else { tokens::accent() }))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if open { tokens::ink() } else { tokens::ink_dim() })
                    .child("First Mate"),
            )
            .child(div().text_size(px(11.)).text_color(tokens::ink_faint()).child("·"))
            .child(indicator)
            .child(div().min_w_0().one_line().text_size(px(11.)).text_color(colour).child(status))
            .child(div().flex_1())
            .when(self.gateway_silent, |d| {
                d.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(tokens::alpha(tokens::attention(), 0.16))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::attention())
                        .child("GW"),
                )
            })
            .when(waiting_cards > 0, |d| {
                d.child(
                    div()
                        .px(px(6.))
                        .h(px(18.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(tokens::alpha(tokens::attention(), 0.20))
                        .border_1()
                        .border_color(tokens::alpha(tokens::attention(), 0.45))
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tokens::attention())
                        .child(waiting_cards.to_string()),
                )
            })
            .when(waiting_cards == 0 && offer_cards > 0, |d| {
                d.child(
                    div()
                        .px(px(6.))
                        .h(px(18.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(tokens::alpha(tokens::accent(), 0.16))
                        .border_1()
                        .border_color(tokens::alpha(tokens::accent(), 0.38))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::accent())
                        .child(offer_cards.to_string()),
                )
            })
            .when(open && pinned, |d| d.child(glyph("pin", 10., tokens::accent())))
            .child(
                svg()
                    .path(icon("chevron-down"))
                    .size(px(11.))
                    .flex_none()
                    .text_color(if open { tokens::ink() } else { tokens::ink_faint() })
                    .with_transformation(Transformation::rotate(percentage(if open { 0.0 } else { 0.5 }))),
            )
    }

    // MARK: - Floating Panel Overlay

    pub(super) fn first_mate_floating_overlay(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.first_mate_panel.open {
            return None;
        }
        if self.first_mate_panel.scroll_to_bottom_next {
            self.first_mate_panel.scroll_to_bottom_next = false;
            self.first_mate_panel.scroll.scroll_to_bottom();
        }

        let viewport = window.viewport_size();
        let win_w = f32::from(viewport.width);
        let win_h = f32::from(viewport.height);
        let width = PANEL_W.min((win_w - 24.0).max(280.0));
        let top_anchored = !platform::MAC;
        let anchor_offset = if top_anchored {
            PANEL_TOP_DOCKED
        } else if self.sidebar_docked() && self.side_tab.is_none() {
            PANEL_BOTTOM_DOCKED + self.update_banner_extra_bottom(cx)
        } else {
            PANEL_BOTTOM_UNDOCKED
        };
        let height = panel_height(win_h).min((win_h - anchor_offset - 16.0).max(200.0));

        let panel_card = self.render_first_mate_panel_card(width, height, cx);

        if self.first_mate_panel.pinned {
            Some(
                deferred(
                    div()
                        .id("first-mate-floating-pinned")
                        .absolute()
                        .left(px(PANEL_LEFT))
                        .when(top_anchored, |d| d.top(px(anchor_offset)))
                        .when(!top_anchored, |d| d.bottom(px(anchor_offset)))
                        .occlude()
                        .child(panel_card),
                )
                .with_priority(1)
                .into_any_element(),
            )
        } else {
            Some(
                deferred(
                    div()
                        .id("first-mate-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|w, _: &MouseDownEvent, window, cx| w.close_first_mate_panel(window, cx)),
                        )
                        .child(
                            div()
                                .id("first-mate-floating-anchor")
                                .absolute()
                                .left(px(PANEL_LEFT))
                                .when(top_anchored, |d| d.top(px(anchor_offset)))
                                .when(!top_anchored, |d| d.bottom(px(anchor_offset)))
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(panel_card),
                        ),
                )
                .with_priority(1)
                .into_any_element(),
            )
        }
    }

    fn render_first_mate_panel_card(&self, width: f32, height: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let lang = self.first_mate_lang();
        let panel_bg = tokens::sidebar_tint();
        let surface_bg = theme::rgb(theme::bg());

        let top_bar = self.render_panel_top_bar(cx);
        let title_row = self.render_panel_title_row(lang, cx);
        let warning = self.render_panel_warning();
        let timeline = self.render_panel_timeline(lang, surface_bg, cx);
        let composer = self.render_panel_composer(lang, surface_bg, cx);

        div()
            .id("first-mate-panel")
            .w(px(width))
            .h(px(height))
            .rounded(px(14.))
            .bg(panel_bg)
            .border_1()
            .border_color(tokens::separator())
            .shadow_lg()
            .occlude()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family(SYSTEM)
            .capture_key_down(cx.listener(Self::on_first_mate_panel_key_down))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_none()
                    .px(px(15.))
                    .pt(px(11.))
                    .pb(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(tokens::hairline())
                    .child(top_bar)
                    .child(title_row)
                    .when_some(warning, |d, w| d.child(w)),
            )
            .child(timeline)
            .child(composer)
            .into_any_element()
    }

    fn render_panel_top_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pinned = self.first_mate_panel.pinned;
        let mut usage_row = div()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .font_family(MONO)
            .text_size(px(10.))
            .line_height(px(14.));
        for (i, r) in self.usage.iter().enumerate() {
            if let Some(seg) = r.segments.first() {
                let tint = match seg.severity.as_str() {
                    "warn" => tokens::attention(),
                    "critical" => tokens::danger(),
                    _ => tokens::ink_dim(),
                };
                usage_row = usage_row
                    .when(i > 0, |d| d.child(div().mx(px(2.)).text_color(tokens::ink_faint()).child("·")))
                    .child(div().text_color(tokens::ink_faint()).child(format!("{} {}", r.name, seg.label)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(tint).child(seg.percent.clone()));
            }
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::ink_faint())
                    .child("Seahelm"),
            )
            .when(self.gateway_silent, |d| {
                d.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(tokens::alpha(tokens::attention(), 0.14))
                        .text_size(px(10.))
                        .text_color(tokens::attention())
                        .child("Gateway offline"),
                )
            })
            .child(div().flex_1())
            .when(!self.usage.is_empty(), |d| d.child(usage_row))
            .child(
                div()
                    .id("first-mate-expand")
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.open_first_mate_chat(window, cx)))
                    .child(glyph("maximize-2", 11., tokens::ink_faint())),
            )
            .child(
                div()
                    .id("first-mate-pin")
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(pinned, |d| {
                        d.bg(tokens::alpha(tokens::accent(), 0.18))
                            .border_1()
                            .border_color(tokens::alpha(tokens::accent(), 0.45))
                    })
                    .when(!pinned, |d| d.hover(|s| s.bg(tokens::row_hover())))
                    .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                        w.first_mate_panel.pinned = !w.first_mate_panel.pinned;
                        cx.notify();
                    }))
                    .child(glyph("pin", 11., if pinned { tokens::accent() } else { tokens::ink_faint() })),
            )
            .child(
                div()
                    .id("first-mate-close")
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.close_first_mate_panel(window, cx)))
                    .child(glyph("x", 11., tokens::ink_faint())),
            )
            .into_any_element()
    }

    fn render_panel_title_row(&self, lang: Lang, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (status, colour) = self.first_mate_status();
        let fm_enabled = self.first_mate.as_ref().is_some_and(|f| f.enabled);
        let fm_busy = fm_enabled && self.first_mate.as_ref().is_some_and(|f| f.activity == "thinking");
        let core_online = self.first_mate.is_some();
        let waiting_count = self.cards.iter().filter(|c| c.needs_user()).count();
        let total_pending = self.cards.len();
        let filtering = self.first_mate_panel.filtering_todos;

        let dot = if fm_busy {
            svg()
                .path(icon("spinner-arc"))
                .size(px(10.))
                .flex_none()
                .text_color(tokens::running())
                .with_transformation(Transformation::rotate(percentage(self.spin_phase as f32 / SPIN_STEPS as f32)))
                .into_any_element()
        } else {
            div().size(px(6.)).rounded_full().flex_none().bg(colour).into_any_element()
        };

        let filter_tint = if filtering {
            tokens::accent()
        } else if waiting_count > 0 {
            tokens::attention()
        } else if total_pending > 0 {
            tokens::accent()
        } else {
            tokens::ink_faint()
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(7.))
            .child(glyph("ship-wheel", 13., tokens::accent()))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::ink())
                    .child("First Mate"),
            )
            .child(dot)
            .child(div().text_size(px(11.5)).text_color(colour).child(status))
            .child(div().flex_1())
            .when(core_online && !fm_enabled, |d| {
                d.child(
                    action_pill("fm-turn-on", "power", lang.turn_on(), tokens::accent(), false)
                        .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.turn_on_first_mate(cx))),
                )
            })
            .when(fm_busy, |d| {
                d.child(
                    action_pill("fm-stop", "square", lang.stop(), tokens::ink(), false)
                        .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.stop_first_mate(cx))),
                )
            })
            .child(
                action_pill(
                    "fm-filter-todos",
                    "list-filter",
                    &lang.todo_count(total_pending),
                    filter_tint,
                    filtering,
                )
                .when(total_pending == 0 && !filtering, |d| d.opacity(0.55))
                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                    w.first_mate_panel.filtering_todos = !w.first_mate_panel.filtering_todos;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    pub(super) fn render_panel_warning(&self) -> Option<gpui::AnyElement> {
        if self.first_mate.is_some() {
            return None;
        }
        let msg = if self.first_mate_lang().is_zh() {
            "seahelm-core 未响应——当前展示为上次同步记录。"
        } else {
            "seahelm-core is not answering — showing last heard state."
        };
        Some(
            div()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(tokens::alpha(tokens::attention(), 0.12))
                .border_1()
                .border_color(tokens::alpha(tokens::attention(), 0.35))
                .text_size(px(11.))
                .text_color(tokens::ink())
                .child(msg)
                .into_any_element(),
        )
    }

    pub(super) fn live_card_source_labels(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for card in &self.cards {
            if card.pane_session_key == FIRST_MATE_SESSION || card.is_first_mates() {
                out.insert(card.id.clone(), "First Mate".into());
                continue;
            }
            let tag = card_pane_tag(self.pane_facts.get(&card.pane_session_key));
            let wt = if !card.branch.is_empty() {
                card.branch.clone()
            } else {
                short_name(&card.worktree_path)
            };
            let place = if card.project.is_empty() { wt } else { format!("{} · {wt}", card.project) };
            let label = match tag {
                Some(t) if !place.is_empty() => format!("{t} · {place}"),
                Some(t) => t,
                None => place,
            };
            if !label.is_empty() {
                out.insert(card.id.clone(), label);
            }
        }
        out
    }

    fn render_panel_timeline(
        &self,
        lang: Lang,
        surface_bg: Rgba,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let source_labels = self.live_card_source_labels();
        let items = build_timeline_items(&self.first_mate_panel.messages, &self.cards, &source_labels);
        let rows = build_display_rows(&items, self.first_mate_panel.filtering_todos, &self.cards);
        let fm_enabled = self.first_mate.as_ref().is_some_and(|f| f.enabled);
        let now = fleet::now();

        let mut list = div()
            .id("first-mate-timeline")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.first_mate_panel.scroll)
            .bg(surface_bg)
            .px(px(14.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(7.));

        if rows.is_empty() {
            let empty_msg = if self.first_mate_panel.filtering_todos {
                lang.no_todos()
            } else if fm_enabled {
                lang.nothing_said()
            } else {
                lang.first_mate_off()
            };
            list = list.child(
                div()
                    .py(px(16.))
                    .text_size(px(11.5))
                    .line_height(px(17.))
                    .text_color(tokens::ink_dim())
                    .child(empty_msg),
            );
        } else {
            for (idx, row) in rows.iter().enumerate() {
                match row {
                    DisplayRow::Item(item) => {
                        let top_gap = idx > 0 && item.starts_section();
                        list = list.child(
                            div()
                                .when(top_gap, |d| d.pt(px(6.)))
                                .child(self.render_timeline_item(item, &source_labels, now, lang, cx)),
                        );
                    }
                    DisplayRow::MoreSuggestions { id, items: older } => {
                        let is_open = self.first_mate_panel.expanded.contains(id);
                        let toggle_id = id.clone();
                        let mut group = div().flex().flex_col().gap(px(6.)).child(
                            div()
                                .id(SharedString::from(format!("fm-more-{id}")))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.))
                                .cursor_pointer()
                                .hover(|s| s.bg(tokens::row_hover()))
                                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                    w.toggle_expanded(toggle_id.clone(), cx)
                                }))
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(px(10.))
                                        .text_color(tokens::ink_faint())
                                        .child(if is_open {
                                            format!("··· {}", lang.collapse())
                                        } else {
                                            lang.more_suggestions(older.len())
                                        }),
                                )
                                .child(div().flex_1())
                                .child(
                                    svg()
                                        .path(icon("chevron-down"))
                                        .size(px(10.))
                                        .text_color(tokens::ink_faint())
                                        .with_transformation(Transformation::rotate(percentage(if is_open {
                                            0.5
                                        } else {
                                            0.0
                                        }))),
                                ),
                        );
                        if is_open {
                            for item in older {
                                group = group.child(self.render_timeline_item(item, &source_labels, now, lang, cx));
                            }
                        }
                        list = list.child(group);
                    }
                }
            }
        }

        list.into_any_element()
    }

    fn render_timeline_item(
        &self,
        item: &TimelineItem,
        source_labels: &HashMap<String, String>,
        now: f64,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let gutter = 24.0;
        match &item.kind {
            TimelineItemKind::User(text) => div()
                .flex()
                .flex_row()
                .justify_end()
                .pl(px(40.))
                .child(
                    div()
                        .px(px(11.))
                        .py(px(7.))
                        .rounded(px(11.))
                        .bg(tokens::alpha(tokens::accent(), 0.18))
                        .border_1()
                        .border_color(tokens::alpha(tokens::accent(), 0.30))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(tokens::ink())
                        .child(text.clone()),
                )
                .into_any_element(),

            TimelineItemKind::Assistant { text, tools } => {
                let is_open = self.first_mate_panel.expanded.contains(&item.id);
                let (preview, is_long) = preview_text(text);
                let shown = if is_open || !is_long { text.trim().to_string() } else { preview };
                let item_id = item.id.clone();

                div()
                    .pl(px(gutter))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.5))
                            .text_color(tokens::ink())
                            .child(shown),
                    )
                    .when(is_long || tools.is_some(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .when(is_long, |row| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("fm-reply-more-{}", item.id)))
                                            .cursor_pointer()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(3.))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens::ink_dim())
                                            .hover(|s| s.text_color(tokens::ink()))
                                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                                w.toggle_expanded(item_id.clone(), cx)
                                            }))
                                            .child(if is_open { lang.less() } else { lang.more() })
                                            .child(
                                                svg()
                                                    .path(icon("chevron-down"))
                                                    .size(px(9.))
                                                    .text_color(tokens::ink_faint())
                                                    .with_transformation(Transformation::rotate(percentage(
                                                        if is_open { 0.5 } else { 0.0 },
                                                    ))),
                                            ),
                                    )
                                })
                                .child(div().flex_1())
                                .when_some(tools.clone(), |row, t| {
                                    row.child(
                                        div()
                                            .min_w_0()
                                            .one_line()
                                            .font_family(MONO)
                                            .text_size(px(9.5))
                                            .text_color(tokens::ink_faint())
                                            .child(t),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            }

            TimelineItemKind::Thinking(text) => div()
                .pl(px(gutter))
                .text_size(px(11.))
                .line_height(px(15.5))
                .text_color(tokens::ink_faint())
                .overflow_hidden()
                .line_clamp(2)
                .child(text.clone())
                .into_any_element(),

            TimelineItemKind::Tools(summary) => div()
                .pl(px(gutter))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(
                    svg()
                        .path(icon("spinner-arc"))
                        .size(px(10.))
                        .flex_none()
                        .text_color(tokens::running())
                        .with_transformation(Transformation::rotate(percentage(
                            self.spin_phase as f32 / SPIN_STEPS as f32,
                        ))),
                )
                .child(
                    div()
                        .min_w_0()
                        .one_line()
                        .font_family(MONO)
                        .text_size(px(10.))
                        .text_color(tokens::ink_dim())
                        .child(summary.clone()),
                )
                .into_any_element(),

            TimelineItemKind::Note(text) => {
                let display = if text == "Stopped with an error" {
                    lang.stopped_with_error().to_string()
                } else {
                    text.clone()
                };
                div()
                    .pl(px(gutter))
                    .text_size(px(10.5))
                    .line_height(px(15.))
                    .text_color(tokens::ink_dim())
                    .child(display)
                    .into_any_element()
            }

            TimelineItemKind::Brief(text) => {
                let mut lines = text.lines();
                let title = lines.next().unwrap_or("").to_string();
                let rest: Vec<String> = lines.map(str::to_string).collect();
                let mut box_el = div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(9.))
                    .bg(tokens::sidebar_tint())
                    .border_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(glyph("ship-wheel", 10., tokens::accent()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens::ink())
                                    .child(title),
                            ),
                    );
                for line in rest {
                    box_el = box_el.child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(15.5))
                            .text_color(tokens::ink_dim())
                            .child(line),
                    );
                }
                box_el.into_any_element()
            }

            TimelineItemKind::Decision(options) => {
                let waiting_card = self.cards.iter().find(|c| {
                    c.pane_session_key == FIRST_MATE_SESSION
                        && (c.options == *options || c.labels == *options)
                });
                let mut row = div().pl(px(gutter)).pt(px(2.)).flex().flex_row().flex_wrap().gap(px(6.));
                for (idx, opt) in options.iter().enumerate() {
                    let live_id = waiting_card.map(|c| c.id.clone());
                    let primary = live_id.is_some() && idx == 0;
                    let mut chip = div()
                        .id(SharedString::from(format!("fm-decision-{}-{idx}", item.id)))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded_full()
                        .text_size(px(11.))
                        .font_weight(if primary { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .when(primary, |d| {
                            d.bg(tokens::accent()).text_color(gpui::rgb(0x0b1215))
                        })
                        .when(!primary && live_id.is_some(), |d| {
                            d.bg(tokens::row_hover()).border_1().border_color(tokens::hairline()).text_color(tokens::ink())
                        })
                        .when(live_id.is_none(), |d| {
                            d.border_1().border_color(tokens::hairline()).text_color(tokens::ink_faint())
                        })
                        .child(opt.clone());
                    if let Some(cid) = live_id {
                        chip = chip
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                w.answer_card(cid.clone(), idx, cx);
                            }));
                    }
                    row = row.child(chip);
                }
                row.into_any_element()
            }

            TimelineItemKind::Event { headline, full, style } => {
                let is_open = self.first_mate_panel.expanded.contains(&item.id);
                let (icon_name, tint) = match style {
                    EventStyle::CiFailed => ("x", tokens::danger()),
                    EventStyle::Merged => ("git-merge", tokens::merged()),
                    EventStyle::Scheduled => ("clock", tokens::accent()),
                    EventStyle::Outcome => ("check", tokens::running()),
                    EventStyle::Other => ("ship-wheel", tokens::attention()),
                };
                let stamp = if item.ts > 0.0 && now >= item.ts {
                    fleet::relative_age((now - item.ts).max(0.0))
                } else {
                    String::new()
                };
                let toggle_id = item.id.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("fm-ev-{}", item.id)))
                            .cursor_pointer()
                            .rounded(px(6.))
                            .py(px(2.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.))
                            .hover(|s| s.opacity(0.85))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                w.toggle_expanded(toggle_id.clone(), cx)
                            }))
                            .child(
                                div()
                                    .size(px(18.))
                                    .rounded_full()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(tokens::alpha(tint, 0.16))
                                    .child(glyph(icon_name, 9., tint)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .one_line()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens::ink())
                                    .child(headline.clone()),
                            )
                            .child(div().flex_1())
                            .when(!stamp.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .font_family(MONO)
                                        .text_size(px(10.))
                                        .text_color(tokens::ink_faint())
                                        .child(stamp),
                                )
                            })
                            .child(
                                svg()
                                    .path(icon("chevron-down"))
                                    .size(px(9.))
                                    .flex_none()
                                    .text_color(tokens::ink_faint())
                                    .with_transformation(Transformation::rotate(percentage(if is_open {
                                        0.5
                                    } else {
                                        0.0
                                    }))),
                            ),
                    )
                    .when(is_open, |d| {
                        d.child(
                            div()
                                .ml(px(gutter))
                                .p(px(9.))
                                .rounded(px(8.))
                                .bg(tokens::sidebar_tint())
                                .border_1()
                                .border_color(tokens::hairline())
                                .font_family(MONO)
                                .text_size(px(10.5))
                                .line_height(px(15.))
                                .text_color(tokens::ink_dim())
                                .child(full.clone()),
                        )
                    })
                    .into_any_element()
            }

            TimelineItemKind::Card(entry) => {
                let live = self.cards.iter().find(|c| c.id == entry.id);
                let state = entry.effective_state(live);
                if state == CardState::Pending {
                    if let Some(live_card) = live {
                        let source = source_labels
                            .get(&live_card.id)
                            .cloned()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                if !entry.source_label.is_empty() {
                                    entry.source_label.clone()
                                } else {
                                    "First Mate".into()
                                }
                            });
                        return self.render_waiting_card(live_card, &source, lang, cx);
                    }
                }
                let summary = card_summary_line(entry, state, now, lang);
                div()
                    .pl(px(gutter))
                    .py(px(2.))
                    .one_line()
                    .text_size(px(10.5))
                    .font_weight(if state == CardState::Answered {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if state == CardState::Answered {
                        tokens::ink_dim()
                    } else {
                        tokens::ink_faint()
                    })
                    .child(summary)
                    .into_any_element()
            }
        }
    }

    pub(super) fn render_waiting_card(
        &self,
        card: &Card,
        source_label: &str,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let is_suggestion = card.kind == "suggestion" && !card.waiting;
        let tint = match card.kind.as_str() {
            "suggestion" if card.waiting => tokens::waiting(),
            "suggestion" | "page" => tokens::accent(),
            "approval" | "proposal" => tokens::attention(),
            _ => tokens::accent(),
        };
        let submit = self.card_submits.get(&card.id);
        let live = self.first_mate.is_some() && !matches!(submit, Some(Submit::Sending));

        let expand_key = format!("card-body:{}", card.id);
        let is_expanded = self.first_mate_panel.expanded.contains(&expand_key);
        let cleaned_body = card_body(card);
        let (preview, needs_more) = preview_text(&cleaned_body);
        let shown_body = if is_expanded || !needs_more { cleaned_body } else { preview };

        let dismiss_id = card.id.clone();
        let reveal_wt = card.worktree_path.clone();
        let reveal_pane = card.pane_session_key.clone();
        let can_reveal = !reveal_wt.is_empty()
            || (!reveal_pane.is_empty() && reveal_pane != FIRST_MATE_SESSION);

        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .min_w_0()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(if is_suggestion {
                        tokens::row_hover()
                    } else {
                        tokens::alpha(tint, 0.14)
                    })
                    .border_1()
                    .border_color(if is_suggestion {
                        tokens::hairline()
                    } else {
                        tokens::alpha(tint, 0.30)
                    })
                    .font_family(MONO)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_suggestion { tokens::ink_dim() } else { tokens::ink() })
                    .one_line()
                    .child(source_label.to_string()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("fm-card-dismiss-{}", card.id)))
                    .size(px(20.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(live, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(tokens::row_hover()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                w.dismiss_card(dismiss_id.clone(), cx);
                            }))
                    })
                    .child(glyph("x", 9., tokens::ink_faint())),
            );

        let options_el = if is_suggestion {
            let mut wrap = div().flex().flex_row().flex_wrap().gap(px(6.));
            for (i, label) in card.labels.iter().enumerate() {
                let cid = card.id.clone();
                let mut chip = div()
                    .id(SharedString::from(format!("fm-card-opt-{}-{i}", card.id)))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(tokens::row_hover())
                    .border_1()
                    .border_color(tokens::hairline())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens::ink())
                    .child(label.clone());
                if live {
                    chip = chip
                        .cursor_pointer()
                        .hover(|s| s.border_color(tokens::alpha(tint, 0.55)).bg(tokens::alpha(tint, 0.12)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                            w.answer_card(cid.clone(), i, cx);
                        }));
                } else {
                    chip = chip.opacity(0.45);
                }
                wrap = wrap.child(chip);
            }
            wrap.into_any_element()
        } else {
            let mut col = div().flex().flex_col().gap(px(5.));
            for (i, label) in card.labels.iter().enumerate() {
                let cid = card.id.clone();
                let detail = card.detail_for_label(i).trim().to_string();
                let mut row = div()
                    .id(SharedString::from(format!("fm-card-opt-{}-{i}", card.id)))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(tokens::row_hover())
                    .border_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(5.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(tokens::alpha(tint, 0.16))
                            .font_family(MONO)
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(tint)
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens::ink())
                                    .child(label.clone()),
                            )
                            .when(!detail.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .line_height(px(15.))
                                        .text_color(tokens::ink_dim())
                                        .child(detail),
                                )
                            }),
                    );
                if live {
                    row = row
                        .cursor_pointer()
                        .hover(|s| s.border_color(tokens::alpha(tint, 0.55)).bg(tokens::alpha(tint, 0.12)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                            w.answer_card(cid.clone(), i, cx);
                        }));
                } else {
                    row = row.opacity(0.45);
                }
                col = col.child(row);
            }
            col.into_any_element()
        };

        let status = match submit {
            Some(Submit::Sending) => Some(("Sending…".to_string(), tokens::ink_faint())),
            Some(Submit::Failed(why)) => Some((format!("{why} — try again"), tokens::danger())),
            None => None,
        };

        let page_id = card.id.clone();
        let more_key = expand_key.clone();

        div()
            .id(SharedString::from(format!("fm-card-{}", card.id)))
            .p(px(11.))
            .rounded(px(11.))
            .bg(if is_suggestion {
                tokens::sidebar_tint()
            } else {
                tokens::alpha(tint, 0.07)
            })
            .border_1()
            .border_color(if is_suggestion {
                tokens::hairline()
            } else {
                tokens::alpha(tint, 0.35)
            })
            .when(!is_suggestion, |d| d.border_l_2().border_color(tokens::alpha(tint, 0.55)))
            .when(can_reveal, |d| {
                d.cursor_pointer().on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                    w.reveal_card_from_panel(reveal_wt.clone(), reveal_pane.clone(), window, cx);
                }))
            })
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(head)
            .when(card.is_agent_question() && !card.header.trim().is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::ink_dim())
                        .child(card.header.clone()),
                )
            })
            .when(!shown_body.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.5))
                                .text_color(tokens::ink())
                                .child(shown_body),
                        )
                        .when(needs_more, |col| {
                            col.child(
                                div()
                                    .id(SharedString::from(format!("fm-card-more-{}", card.id)))
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens::ink_dim())
                                    .hover(|s| s.text_color(tokens::ink()))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                        w.toggle_expanded(more_key.clone(), cx);
                                    }))
                                    .child(if is_expanded { lang.less() } else { lang.more() }),
                            )
                        }),
                )
            })
            .when(card.kind == "page", |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .id(SharedString::from(format!("fm-card-page-{}", card.id)))
                                .px(px(12.))
                                .py(px(5.))
                                .rounded_full()
                                .bg(tokens::accent())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(gpui::rgb(0x0b1215))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                                    w.open_page_from_panel(page_id.clone(), window, cx);
                                }))
                                .child(lang.open_page()),
                        ),
                )
            })
            .when(!card.labels.is_empty(), |d| d.child(options_el))
            .when_some(status, |d, (msg, col)| {
                d.child(div().text_size(px(10.5)).text_color(col).child(msg))
            })
            .into_any_element()
    }

    pub(super) fn render_panel_composer(
        &self,
        lang: Lang,
        _surface_bg: Rgba,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut col = div()
            .flex_none()
            .px(px(14.))
            .pt(px(8.))
            .pb(px(12.))
            .border_t_1()
            .border_color(tokens::hairline())
            .flex()
            .flex_col()
            .gap(px(6.));

        if !self.first_mate_panel.menu_items.is_empty() {
            let mut menu = div()
                .p(px(4.))
                .rounded(px(9.))
                .bg(theme::rgb(theme::bg()))
                .border_1()
                .border_color(tokens::separator())
                .flex()
                .flex_col()
                .gap(px(1.));
            for (idx, item) in self.first_mate_panel.menu_items.iter().enumerate() {
                let selected = idx == self.first_mate_panel.menu_sel;
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("fm-menu-item-{idx}")))
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(7.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(tokens::row_selected()))
                        .when(!selected, |d| d.hover(|s| s.bg(tokens::row_hover())))
                        .on_mouse_move(cx.listener(move |w, _, _, cx| {
                            if w.first_mate_panel.menu_sel != idx {
                                w.first_mate_panel.menu_sel = idx;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                            w.first_mate_panel.menu_sel = idx;
                            w.accept_first_mate_menu_selection(cx);
                            let focus = w.first_mate_panel.composer.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }))
                        .child(
                            div()
                                .font_family(MONO)
                                .text_size(px(11.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(tokens::attention())
                                .child(item.trigger.to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(MONO)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens::ink())
                                .child(item.name.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .one_line()
                                .text_size(px(10.5))
                                .text_color(tokens::ink_dim())
                                .child(item.desc.clone()),
                        ),
                );
            }
            col = col.child(menu);
        }

        if let Some(reply) = &self.first_mate_panel.command_reply {
            let mut btns = div().flex().flex_row().flex_wrap().gap(px(5.));
            for (bi, btn) in reply.buttons.iter().enumerate() {
                let line = btn.line.clone();
                btns = btns.child(
                    div()
                        .id(SharedString::from(format!("fm-cmd-btn-{bi}")))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(tokens::alpha(tokens::accent(), 0.45))
                        .text_size(px(10.5))
                        .text_color(tokens::ink())
                        .cursor_pointer()
                        .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.14)))
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                            w.submit_first_mate_line(line.clone(), cx);
                        }))
                        .child(btn.label.clone()),
                );
            }

            col = col.child(
                div()
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::rgb(theme::bg()))
                    .border_1()
                    .border_color(if reply.is_error {
                        tokens::alpha(tokens::danger(), 0.45)
                    } else {
                        tokens::hairline()
                    })
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("fm-cmd-reply-scroll")
                                    .flex_1()
                                    .min_w_0()
                                    .max_h(px(140.))
                                    .overflow_y_scroll()
                                    .text_size(px(11.))
                                    .line_height(px(15.5))
                                    .text_color(if reply.is_error { tokens::danger() } else { tokens::ink() })
                                    .child(reply.text.clone()),
                            )
                            .child(
                                div()
                                    .id("fm-cmd-reply-close")
                                    .size(px(18.))
                                    .rounded(px(4.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(tokens::row_hover()))
                                    .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                        w.first_mate_panel.command_reply = None;
                                        cx.notify();
                                    }))
                                    .child(glyph("x", 9., tokens::ink_faint())),
                            ),
                    )
                    .when(!reply.buttons.is_empty(), |d| d.child(btns)),
            );
        }

        if let Some(err) = &self.first_mate_panel.send_error {
            let retry_draft = self.first_mate_panel.last_failed_draft.clone();
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(px(10.5))
                            .text_color(tokens::attention())
                            .child(err.clone()),
                    )
                    .when_some(retry_draft, |d, draft| {
                        d.child(
                            div()
                                .id("fm-send-retry")
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens::accent())
                                .hover(|s| s.opacity(0.8))
                                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                    let cur = w.first_mate_panel.composer.read(cx).text().trim().to_string();
                                    let to_send = if cur.is_empty() { draft.clone() } else { cur };
                                    w.submit_first_mate_line(to_send, cx);
                                }))
                                .child(lang.retry()),
                        )
                    }),
            );
        }

        let can_send = !self.first_mate_panel.composer.read(cx).text().trim().is_empty()
            && !self.first_mate_panel.sending;

        col = col.child(
            div()
                .id("fm-composer-box")
                .px(px(10.))
                .py(px(4.))
                .rounded(px(9.))
                .bg(theme::rgb(theme::bg()))
                .border_1()
                .border_color(tokens::separator())
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.))
                .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    let focus = w.first_mate_panel.composer.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }))
                .child(glyph("chevron-right", 10., tokens::ink_faint()))
                .child(div().flex_1().min_w_0().child(self.first_mate_panel.composer.clone()))
                .child(
                    div()
                        .id("fm-composer-send")
                        .size(px(24.))
                        .rounded(px(6.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(can_send, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.16)))
                                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                    w.on_first_mate_composer_submit(cx);
                                }))
                        })
                        .when(!can_send, |d| d.opacity(0.35))
                        .child(glyph("send", 11., if can_send { tokens::accent() } else { tokens::ink_faint() })),
                ),
        );

        col.into_any_element()
    }
}

pub(super) fn action_pill(
    id: &'static str,
    icon_name: &'static str,
    label: &str,
    tint: Rgba,
    filled: bool,
) -> gpui::Stateful<gpui::Div> {
    let fg = if filled { gpui::rgb(0x0b1215) } else { tint };
    div()
        .id(id)
        .px(px(8.))
        .h(px(22.))
        .rounded_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .cursor_pointer()
        .bg(if filled { tint } else { tokens::alpha(tint, 0.14) })
        .hover(|s| s.opacity(0.88))
        .child(glyph(icon_name, 9., fg))
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(label.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_client::TimelineCardSource;

    fn msg(seq: u64, kind: &str, text: Option<&str>) -> TimelineMessage {
        TimelineMessage {
            seq,
            pane_id: FIRST_MATE_SESSION.into(),
            pane_session_key: FIRST_MATE_SESSION.into(),
            kind: kind.into(),
            ts: seq as f64 * 10.0,
            text: text.map(str::to_string),
            count: 1,
            ..Default::default()
        }
    }

    #[test]
    fn event_headlines_match_macos_opened_surface() {
        let ci = "[seahelm event] ci.failed · rule check-ci\nworktree: /repo/wt (branch feat/auth)\nPR: #42 https://github.com/o/r/pull/42";
        assert_eq!(parse_event_text(ci), ("CI failed · PR #42".into(), EventStyle::CiFailed));

        let merged = "[seahelm event] pr.merged · rule sweep\nworktree: /repo/wt (branch fix-bug)";
        assert_eq!(parse_event_text(merged), ("PR merged · fix-bug".into(), EventStyle::Merged));

        let sched = "[seahelm event] schedule · rule morning-check";
        assert_eq!(parse_event_text(sched), ("Scheduled · morning-check".into(), EventStyle::Scheduled));

        let outcome = "[seahelm] The user approved worktree.delete";
        assert_eq!(parse_event_text(outcome), ("The user approved worktree.delete".into(), EventStyle::Outcome));
    }

    #[test]
    fn folds_tool_runs_into_assistant_replies_and_keeps_trailing_tools() {
        let mut t1 = msg(1, "tool", None);
        t1.tool = Some("Bash".into());
        let mut t2 = msg(2, "tool", None);
        t2.tool = Some("Bash".into());
        t2.count = 2;
        let mut t3 = msg(3, "tool", None);
        t3.tool = Some("Read".into());
        let reply = msg(4, "assistant", Some("Checked PR #42; rerunning failed job."));
        let mut t4 = msg(5, "tool", None);
        t4.tool = Some("Grep".into());

        let items = build_timeline_items(&[t1, t2, t3, reply, t4], &[], &HashMap::new());
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].kind,
            TimelineItemKind::Assistant {
                text: "Checked PR #42; rerunning failed job.".into(),
                tools: Some("Bash ×3 · Read".into()),
            }
        );
        assert_eq!(items[1].kind, TimelineItemKind::Tools("Grep".into()));
    }

    #[test]
    fn merges_card_lifecycle_rows_and_filters_todos() {
        let mut c_open = msg(10, "card", Some("Delete merged worktree?"));
        c_open.card_id = Some("c1".into());
        c_open.card_kind = Some("approval".into());
        c_open.state = Some("pending".into());
        c_open.source = Some(TimelineCardSource { pane: FIRST_MATE_SESSION.into(), label: "First Mate".into() });

        let mut c_done = msg(15, "card", None);
        c_done.card_id = Some("c1".into());
        c_done.state = Some("answered".into());
        c_done.option = Some("Approve".into());

        let live = Card {
            id: "c2".into(),
            kind: "question".into(),
            pane_session_key: "seahelm-wt".into(),
            worktree_path: "/repo/wt".into(),
            branch: "feat-ui".into(),
            message: "Pick layout?".into(),
            labels: vec!["Floating".into(), "Fullscreen".into()],
            created_at: 200.0,
            ..Default::default()
        };

        let items = build_timeline_items(&[c_open, c_done], std::slice::from_ref(&live), &HashMap::new());
        assert_eq!(items.len(), 2);
        match &items[0].kind {
            TimelineItemKind::Card(entry) => {
                assert_eq!(entry.id, "c1");
                assert_eq!(entry.state, CardState::Answered);
                assert_eq!(
                    card_summary_line(entry, entry.state, 160.0, Lang::En),
                    "✓ You chose Approve: Delete merged worktree? · 10s"
                );
            }
            other => panic!("unexpected {other:?}"),
        }

        let filtered = build_display_rows(&items, true, std::slice::from_ref(&live));
        assert_eq!(filtered.len(), 1);
        match &filtered[0] {
            DisplayRow::Item(item) => assert_eq!(item.id, "card:c2"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn completes_slash_at_and_hash_tokens() {
        assert_eq!(trailing_token("/st"), Some(('/', "st".into(), "/st".into())));
        assert_eq!(trailing_token("ask @sea"), Some(('@', "sea".into(), "@sea".into())));
        assert_eq!(trailing_token("check #1"), Some(('#', "1".into(), "#1".into())));
        assert_eq!(trailing_token("//compact"), None);
        assert_eq!(trailing_token("/status "), None);

        let completed = apply_token_completion("please check @sea", "@sea", '@', "seahelm/main");
        assert_eq!(completed, "please check @seahelm/main ");
    }
}
