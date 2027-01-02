//! Full-window First Mate conversation page for GPUI.
//!
//! Renders in the center column of `Workspace` when `first_mate_panel.full_page`
//! is active, sharing state (`messages`, `composer`, `cards`, `command_reply`)
//! with the compact floating panel while upgrading the reading experience to
//! match `seahelm-web` and macOS `FirstMateChatView`:
//!
//! - Full block-level Markdown rendering (headings, paragraphs, fenced code
//!   blocks with Copy, checklists, bullet/ordered lists, blockquotes, GFM
//!   tables, thematic breaks) with no 3-line truncation.
//! - Foldable tool-call groups (2+ consecutive calls collapse to a summary row
//!   and expand on click to show per-call details; single calls stay inline).
//! - Collapsible thinking blocks, expandable `[seahelm event]` headers, daily
//!   briefs, inline actionable cards, and resolved card summaries.
//! - Paginated history (`message.history`) via "Load earlier messages".
//! - Linked Docs workflow: clicking `.md ↗` chips or the `Docs` button opens
//!   First Mate's Markdown files (`~/.config/seahelm/first-mate/`) in GPUI's
//!   right-hand Browser column while keeping the conversation open.
//! - Pure conversation surface — no raw PTY terminal toggle.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    div, percentage, prelude::*, px, svg, ClickEvent, ClipboardItem, Context, Focusable,
    FontWeight, KeyDownEvent, SharedString, Transformation, Window,
};

use super::first_mate_panel::{
    action_pill, card_summary_line, merge_card_entries, parse_event_text, CardState,
    CardTimelineEntry, EventStyle, Lang,
};
use super::{glyph, short_name, OneLine, Workspace, SPIN_STEPS};
use crate::assets::icon;
use crate::core_client::{self, Card, TimelineMessage, FIRST_MATE_SESSION};
use crate::fleet;
use crate::notify;
use crate::platform;
use crate::side_panel::OpenItem;
use crate::theme;
use crate::tokens::{self, MONO, SYSTEM};

const SYSTEM_PROMPT_FILES: &[&str] = &["CLAUDE.MD", "AGENTS.MD", "GEMINI.MD"];
const STANDING_ORDERS: &str = "standing-orders.md";

// MARK: - First Mate Directory & Markdown Doc Helpers

/// `~/.config/seahelm/first-mate` (or platform equivalent under `config_dir`).
pub fn first_mate_dir() -> PathBuf {
    platform::config_dir().join("first-mate")
}

/// Ensures First Mate's workspace directory exists and returns its string path.
pub fn ensure_first_mate_dir() -> String {
    let dir = first_mate_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.to_string_lossy().into_owned()
}

/// Lists `.md` files under `dir` as forward-slash relative paths, placing
/// `standing-orders.md` first and skipping hidden directories and agent system
/// prompt files (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).
pub fn list_markdown_files(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    collect_markdown_files(dir, dir, &mut files);
    files.sort_by(|a, b| {
        let a_standing = a.eq_ignore_ascii_case(STANDING_ORDERS);
        let b_standing = b.eq_ignore_ascii_case(STANDING_ORDERS);
        b_standing
            .cmp(&a_standing)
            .then_with(|| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()))
    });
    files
}

fn collect_markdown_files(root: &Path, current: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_markdown_files(root, &path, out);
        } else if path.is_file() {
            let is_md = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            if !is_md {
                continue;
            }
            if SYSTEM_PROMPT_FILES.iter().any(|sys| name.eq_ignore_ascii_case(sys)) {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if !rel_str.is_empty() {
                    out.push(rel_str);
                }
            }
        }
    }
}

/// Resolves a Markdown path reference (relative, `~/...`, or absolute) into a
/// forward-slash relative path inside `dir` if that file exists inside `dir`.
pub fn resolve_markdown_path(raw: &str, dir: &Path) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | ':'))
        .trim_end_matches('.');
    if trimmed.is_empty() || !trimmed.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    let clean = trimmed.trim_start_matches("./");
    let candidate = if let Some(rest) = clean.strip_prefix("~/") {
        let home = platform::home();
        if home.as_os_str().is_empty() {
            return None;
        }
        home.join(rest)
    } else if Path::new(clean).is_absolute() {
        PathBuf::from(clean)
    } else {
        dir.join(clean)
    };
    if !candidate.is_file() {
        return None;
    }
    let canon_dir = std::fs::canonicalize(dir).ok()?;
    let canon_file = std::fs::canonicalize(&candidate).ok()?;
    let rel = canon_file.strip_prefix(&canon_dir).ok()?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    (!rel_str.is_empty()).then_some(rel_str)
}

/// Extracts unique existing First Mate `.md` relative paths referenced in `text`.
pub fn referenced_markdown_files(text: &str, dir: &Path) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push_candidate = |raw: &str| {
        if let Some(rel) = resolve_markdown_path(raw, dir) {
            if seen.insert(rel.clone()) {
                out.push(rel);
            }
        }
    };

    // Scan inline backtick spans first so paths with spaces work too.
    let mut in_tick = false;
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '`' {
            if in_tick {
                let span = &text[start..idx];
                if !span.contains('\n') && span.to_ascii_lowercase().contains(".md") {
                    push_candidate(span);
                }
                in_tick = false;
            } else {
                in_tick = true;
                start = idx + 1;
            }
        }
    }

    // Also scan whitespace-separated tokens and Markdown links `[label](path.md)`.
    for token in text.split_whitespace() {
        if !token.to_ascii_lowercase().contains(".md") {
            continue;
        }
        if let Some(lparen) = token.find("](") {
            let inner = &token[lparen + 2..];
            let end = inner.find(')').unwrap_or(inner.len());
            push_candidate(&inner[..end]);
        }
        push_candidate(token);
    }

    out
}

// MARK: - Full-Page Timeline Projection

/// Merges two slices of `TimelineMessage`, deduplicating by `seq` (preferring
/// `incoming` on conflict) and sorting ascending by `seq`.
pub fn merge_messages(existing: &[TimelineMessage], incoming: &[TimelineMessage]) -> Vec<TimelineMessage> {
    let mut by_seq: HashMap<u64, TimelineMessage> = HashMap::with_capacity(existing.len() + incoming.len());
    for m in existing {
        by_seq.insert(m.seq, m.clone());
    }
    for m in incoming {
        by_seq.insert(m.seq, m.clone());
    }
    let mut out: Vec<TimelineMessage> = by_seq.into_values().collect();
    out.sort_by_key(|m| m.seq);
    out
}

/// Returns the smallest `seq` in `messages`, used as `before_seq` for `message.history`.
pub fn oldest_seq(messages: &[TimelineMessage]) -> Option<u64> {
    messages.iter().map(|m| m.seq).min()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub seq: u64,
    pub tool: String,
    pub detail: Option<String>,
    pub count: u32,
    pub is_error: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolGroup {
    pub key: u64,
    pub calls: Vec<ToolCall>,
    pub is_live: bool,
}

impl ToolGroup {
    pub fn total_count(&self) -> u32 {
        self.calls.iter().map(|c| c.count.max(1)).sum()
    }

    pub fn is_foldable(&self) -> bool {
        self.calls.len() >= 2 || self.total_count() >= 2
    }

    pub fn is_error(&self) -> bool {
        self.calls.iter().any(|c| c.is_error)
    }

    pub fn uniform_tool(&self) -> Option<&str> {
        let first = self.calls.first()?.tool.as_str();
        self.calls.iter().all(|c| c.tool == first).then_some(first)
    }

    pub fn latest_detail(&self) -> Option<&str> {
        self.calls
            .iter()
            .rev()
            .find_map(|c| c.detail.as_deref().map(str::trim).filter(|d| !d.is_empty()))
    }

    /// Compact summary matching `seahelm-web/tool-group.js` & macOS `ToolGroup`.
    pub fn summary_label(&self, lang: Lang) -> String {
        let total = self.total_count();
        if let Some(tool) = self.uniform_tool() {
            if total > 1 {
                format!("{tool} ×{total}")
            } else {
                tool.to_string()
            }
        } else {
            // Preserve order of distinct tool names with counts.
            let mut ordered: Vec<(&str, u32)> = Vec::new();
            for call in &self.calls {
                if let Some((_, c)) = ordered.iter_mut().find(|(t, _)| *t == call.tool.as_str()) {
                    *c += call.count.max(1);
                } else {
                    ordered.push((call.tool.as_str(), call.count.max(1)));
                }
            }
            if ordered.len() <= 3 {
                ordered
                    .into_iter()
                    .map(|(t, c)| if c > 1 { format!("{t} ×{c}") } else { t.to_string() })
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else if lang.is_zh() {
                format!("{total} 次工具调用")
            } else {
                format!("{total} tool calls")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatItemKind {
    User(String),
    Assistant(String),
    ToolGroup(ToolGroup),
    Thinking(String),
    Note(String),
    Brief(String),
    Decision(Vec<String>),
    Event { headline: String, full: String, style: EventStyle },
    Card(CardTimelineEntry),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatItem {
    pub id: String,
    pub ts: f64,
    pub kind: ChatItemKind,
}

impl ChatItem {
    pub fn starts_section(&self) -> bool {
        matches!(
            self.kind,
            ChatItemKind::Event { .. }
                | ChatItemKind::User(_)
                | ChatItemKind::Brief(_)
                | ChatItemKind::Card(_)
        )
    }
}

/// Builds the full-window First Mate timeline where consecutive `tool` rows
/// become a standalone foldable `ToolGroup` (instead of folding into the
/// following assistant reply's footer like the compact popover).
pub fn build_full_timeline(
    messages: &[TimelineMessage],
    live_cards: &[Card],
    source_labels: &HashMap<String, String>,
    is_busy: bool,
) -> Vec<ChatItem> {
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
    let mut out: Vec<ChatItem> = Vec::new();
    let mut pending_tools: Vec<ToolCall> = Vec::new();
    let mut pending_tools_ts: f64 = 0.0;
    let mut held_decision: Option<ChatItem> = None;

    let flush_tools = |tools: &mut Vec<ToolCall>, ts: f64, is_live: bool, out: &mut Vec<ChatItem>| {
        if tools.is_empty() {
            return;
        }
        let key = tools[0].seq;
        let calls = std::mem::take(tools);
        out.push(ChatItem {
            id: format!("tools:{key}"),
            ts,
            kind: ChatItemKind::ToolGroup(ToolGroup { key, calls, is_live }),
        });
    };

    for m in &ordered {
        let text = m.text.as_deref().unwrap_or("").trim();
        match m.kind.as_str() {
            "card" => {
                if let Some(entry) = by_first_seq.get(&m.seq) {
                    if inserted_cards.insert(entry.id.clone()) {
                        flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                        if let Some(h) = held_decision.take() {
                            out.push(h);
                        }
                        out.push(ChatItem {
                            id: format!("card:{}", entry.id),
                            ts: entry.created_at,
                            kind: ChatItemKind::Card(entry.clone()),
                        });
                    }
                }
            }
            "tool" => {
                let Some(tool) = m.tool.as_deref().filter(|t| !t.is_empty()) else { continue };
                if pending_tools.is_empty() {
                    pending_tools_ts = m.ts;
                }
                pending_tools.push(ToolCall {
                    seq: m.seq,
                    tool: tool.to_string(),
                    detail: m.detail.clone(),
                    count: m.count.max(1),
                    is_error: m.is_error,
                });
            }
            "user" if text.starts_with("[seahelm") => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                let (headline, style) = parse_event_text(text);
                out.push(ChatItem {
                    id: format!("event:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Event { headline, full: text.to_string(), style },
                });
            }
            "user" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                out.push(ChatItem {
                    id: format!("user:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::User(text.to_string()),
                });
            }
            "assistant" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                out.push(ChatItem {
                    id: format!("assistant:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Assistant(text.to_string()),
                });
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
            }
            "thinking" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                out.push(ChatItem {
                    id: format!("thinking:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Thinking(text.to_string()),
                });
            }
            "note" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                out.push(ChatItem {
                    id: format!("note:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Note(text.to_string()),
                });
            }
            "brief" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                out.push(ChatItem {
                    id: format!("brief:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Brief(text.to_string()),
                });
            }
            "decision" if !text.is_empty() => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                let opts = if !m.options.is_empty() {
                    m.options.clone()
                } else {
                    text.split(" · ")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                };
                if fm_decision_options.contains(&opts) {
                    continue;
                }
                if opts.len() > 1 {
                    held_decision = Some(ChatItem {
                        id: format!("decision:{}", m.seq),
                        ts: m.ts,
                        kind: ChatItemKind::Decision(opts),
                    });
                } else {
                    out.push(ChatItem {
                        id: format!("note:{}", m.seq),
                        ts: m.ts,
                        kind: ChatItemKind::Note(text.to_string()),
                    });
                }
            }
            "status" if m.status.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("error")) => {
                flush_tools(&mut pending_tools, pending_tools_ts, false, &mut out);
                if let Some(h) = held_decision.take() {
                    out.push(h);
                }
                out.push(ChatItem {
                    id: format!("status:{}", m.seq),
                    ts: m.ts,
                    kind: ChatItemKind::Note("Stopped with an error".into()),
                });
            }
            _ => {}
        }
    }

    flush_tools(&mut pending_tools, pending_tools_ts, is_busy, &mut out);
    if let Some(h) = held_decision.take() {
        out.push(h);
    }
    for entry in card_entries {
        if !inserted_cards.contains(&entry.id) {
            out.push(ChatItem {
                id: format!("card:{}", entry.id),
                ts: entry.created_at,
                kind: ChatItemKind::Card(entry),
            });
        }
    }

    // Keep only the latest standalone decision chip row.
    if let Some(last_idx) = out.iter().rposition(|i| matches!(i.kind, ChatItemKind::Decision(_))) {
        let mut idx = 0;
        out.retain(|item| {
            let keep = !matches!(item.kind, ChatItemKind::Decision(_)) || idx == last_idx;
            idx += 1;
            keep
        });
    }

    // Omit resolved/expired suggestion cards, matching macOS and compact panel.
    let live_by_id: HashMap<&str, &Card> = live_cards.iter().map(|c| (c.id.as_str(), c)).collect();
    out.retain(|item| match &item.kind {
        ChatItemKind::Card(entry) if entry.card_kind == "suggestion" => {
            entry.effective_state(live_by_id.get(entry.id.as_str()).copied()) == CardState::Pending
        }
        _ => true,
    });

    out
}

pub fn filter_pending_todos(items: &[ChatItem], live_cards: &[Card]) -> Vec<ChatItem> {
    let live_by_id: HashMap<&str, &Card> = live_cards.iter().map(|c| (c.id.as_str(), c)).collect();
    items
        .iter()
        .filter(|item| match &item.kind {
            ChatItemKind::Card(entry) => {
                entry.effective_state(live_by_id.get(entry.id.as_str()).copied()) == CardState::Pending
            }
            _ => false,
        })
        .cloned()
        .collect()
}

// MARK: - Block-Level Markdown Parser

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdListItem {
    pub text: String,
    pub checked: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, text: String },
    Paragraph(String),
    CodeBlock { lang: Option<String>, code: String },
    BulletList(Vec<MdListItem>),
    OrderedList(Vec<(usize, String)>),
    Blockquote(String),
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    ThematicBreak,
}

/// Parses CommonMark/GFM block structure (headings, fenced code blocks,
/// checklists, bullet & ordered lists, blockquotes, tables, thematic breaks,
/// paragraphs) for full-window assistant messages.
pub fn parse_markdown_blocks(input: &str) -> Vec<MdBlock> {
    let normalized = input.replace("\r\n", "\n");
    let lines: Vec<String> = normalized.lines().map(str::to_string).collect();
    parse_markdown_lines(&lines)
}

fn parse_markdown_lines(lines: &[String]) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut i = 0;
    let n = lines.len();

    while i < n {
        let line = lines[i].as_str();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if let Some((fence_char, fence_len, lang)) = parse_fence_open(trimmed) {
            i += 1;
            let mut code_lines = Vec::new();
            while i < n {
                let t = lines[i].trim();
                if is_fence_close(t, fence_char, fence_len) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i].as_str());
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang: (!lang.is_empty()).then_some(lang.to_string()),
                code: code_lines.join("\n"),
            });
            continue;
        }

        // ATX Heading (# .. ######)
        if let Some((level, text)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading { level, text });
            i += 1;
            continue;
        }

        // Thematic break (---, ***, ___)
        if is_thematic_break(trimmed) {
            blocks.push(MdBlock::ThematicBreak);
            i += 1;
            continue;
        }

        // GFM Table (header row + separator row)
        if i + 1 < n && looks_like_table_row(trimmed) && is_table_separator(lines[i + 1].trim()) {
            let headers = split_table_cells(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while i < n {
                let r = lines[i].trim();
                if r.is_empty() || !looks_like_table_row(r) {
                    break;
                }
                rows.push(split_table_cells(r));
                i += 1;
            }
            blocks.push(MdBlock::Table { headers, rows });
            continue;
        }

        // Blockquote (> ...)
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < n {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix('>') {
                    quote_lines.push(rest.trim_start_matches(' '));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MdBlock::Blockquote(quote_lines.join("\n")));
            continue;
        }

        // Bullet / Checklist
        if let Some(first) = parse_bullet_item(trimmed) {
            let mut items = vec![first];
            i += 1;
            while i < n {
                let t = lines[i].trim();
                if let Some(item) = parse_bullet_item(t) {
                    items.push(item);
                    i += 1;
                } else if !t.is_empty()
                    && (lines[i].starts_with("  ") || lines[i].starts_with('\t'))
                    && parse_ordered_item(t).is_none()
                    && parse_fence_open(t).is_none()
                {
                    if let Some(last) = items.last_mut() {
                        last.text.push(' ');
                        last.text.push_str(t);
                    }
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MdBlock::BulletList(items));
            continue;
        }

        // Ordered list
        if let Some(first) = parse_ordered_item(trimmed) {
            let mut items = vec![first];
            i += 1;
            while i < n {
                let t = lines[i].trim();
                if let Some(item) = parse_ordered_item(t) {
                    items.push(item);
                    i += 1;
                } else if !t.is_empty()
                    && (lines[i].starts_with("  ") || lines[i].starts_with('\t'))
                    && parse_bullet_item(t).is_none()
                    && parse_fence_open(t).is_none()
                {
                    if let Some(last) = items.last_mut() {
                        last.1.push(' ');
                        last.1.push_str(t);
                    }
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MdBlock::OrderedList(items));
            continue;
        }

        // Paragraph: collect contiguous lines until a blank line or block starter.
        let mut para = vec![line.trim_end()];
        i += 1;
        while i < n {
            let next = lines[i].trim();
            if next.is_empty()
                || parse_fence_open(next).is_some()
                || parse_heading(next).is_some()
                || is_thematic_break(next)
                || next.starts_with('>')
                || parse_bullet_item(next).is_some()
                || parse_ordered_item(next).is_some()
                || (i + 1 < n && looks_like_table_row(next) && is_table_separator(lines[i + 1].trim()))
            {
                break;
            }
            para.push(lines[i].trim_end());
            i += 1;
        }
        blocks.push(MdBlock::Paragraph(para.join("\n")));
    }

    blocks
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, &str)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count * ch.len_utf8()..].trim();
    if ch == '`' && rest.contains('`') {
        return None;
    }
    Some((ch, count, rest))
}

fn is_fence_close(trimmed: &str, ch: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    count >= min_len && trimmed[count * ch.len_utf8()..].trim().is_empty()
}

fn parse_heading(trimmed: &str) -> Option<(u8, String)> {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed.get(hashes..)?;
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    (!text.is_empty()).then_some((hashes as u8, text.to_string()))
}

fn is_thematic_break(trimmed: &str) -> bool {
    let stripped: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if stripped.len() < 3 {
        return false;
    }
    let mut chars = stripped.chars();
    let Some(first) = chars.next() else { return false };
    matches!(first, '-' | '*' | '_') && chars.all(|c| c == first)
}

fn parse_bullet_item(trimmed: &str) -> Option<MdListItem> {
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if let Some(after) = rest.strip_prefix("[ ] ") {
        return Some(MdListItem { text: after.trim().to_string(), checked: Some(false) });
    }
    if let Some(after) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
        return Some(MdListItem { text: after.trim().to_string(), checked: Some(true) });
    }
    Some(MdListItem { text: rest.trim().to_string(), checked: None })
}

fn parse_ordered_item(trimmed: &str) -> Option<(usize, String)> {
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || digits_len > 6 {
        return None;
    }
    let after = &trimmed[digits_len..];
    let rest = after.strip_prefix(". ").or_else(|| after.strip_prefix(") "))?;
    let num = trimmed[..digits_len].parse::<usize>().ok()?;
    Some((num, rest.trim().to_string()))
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|')
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    let cells = split_table_cells(trimmed);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let s = c.trim();
            !s.is_empty() && s.chars().all(|ch| matches!(ch, '-' | ':')) && s.contains('-')
        })
}

fn split_table_cells(trimmed: &str) -> Vec<String> {
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(|c| c.trim().to_string()).collect()
}

// MARK: - Workspace Lifecycle & Full-Page Rendering

impl Workspace {
    /// Opens the full-window First Mate conversation page in the center column,
    /// closing the compact floating popover and linking Files + Browser to
    /// `~/.config/seahelm/first-mate/`.
    pub(super) fn open_first_mate_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.first_mate_panel.full_page;
        self.first_mate_panel.open = false;
        self.first_mate_panel.full_page = true;
        self.first_mate_panel.full_scroll_bottom_next = true;
        self.settings_open = false;
        self.set_gateway_open(false, cx);
        self.browser_maximized = false;
        let _ = ensure_first_mate_dir();
        self.sync_first_mate_placeholder(cx);
        self.side_follow(cx);
        let focus = self.first_mate_panel.composer.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if !was_open {
            notify::log("first_mate.full_chat.open", serde_json::json!({}));
        }
        self.refresh_first_mate_snapshot(cx);
        cx.notify();
    }

    /// Exits the full-window First Mate conversation page back to the selected
    /// worktree's terminal, Browser, and Files sidebar.
    pub(super) fn close_first_mate_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.first_mate_panel.full_page {
            return;
        }
        self.first_mate_panel.full_page = false;
        self.first_mate_panel.menu_items.clear();
        self.browser_maximized = false;
        self.browser_drawer_open = false;
        notify::log("first_mate.full_chat.close", serde_json::json!({}));
        self.side_follow(cx);
        self.refocus_terminal(window, cx);
        cx.notify();
    }

    /// Toggles the full-window First Mate conversation page (`⌘J` / left entry).
    pub(super) fn toggle_first_mate_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_mate_panel.full_page {
            self.close_first_mate_chat(window, cx);
        } else {
            self.open_first_mate_chat(window, cx);
        }
    }

    /// Opens a First Mate Markdown document (relative path under
    /// `~/.config/seahelm/first-mate/`) in GPUI's right-hand Browser column.
    pub(super) fn open_first_mate_doc(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let worktree = ensure_first_mate_dir();
        notify::log("first_mate.open_doc", serde_json::json!({"path": rel_path}));
        self.open_in_browser(OpenItem::File { worktree, path: rel_path }, cx);
    }

    /// Toggles the linked Docs Browser beside First Mate chat. When opening an
    /// empty Browser, automatically opens `standing-orders.md` or the first
    /// `.md` file in `~/.config/seahelm/first-mate/`.
    pub(super) fn toggle_first_mate_docs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir_str = ensure_first_mate_dir();
        if self.browser_on_screen() {
            self.toggle_browser(window, cx);
            return;
        }
        if self.browser_has_open_tabs(&dir_str) {
            self.toggle_browser(window, cx);
            return;
        }
        let files = list_markdown_files(&first_mate_dir());
        if let Some(first) = files.into_iter().next() {
            self.open_first_mate_doc(first, cx);
        } else {
            self.toggle_browser(window, cx);
        }
    }

    /// Fetches the next older page of First Mate conversation messages via
    /// `message.history`.
    pub(super) fn load_earlier_first_mate_history(&mut self, cx: &mut Context<Self>) {
        if self.first_mate_panel.loading_history || !self.first_mate_panel.has_more_history {
            return;
        }
        let combined = merge_messages(&self.first_mate_panel.older_messages, &self.first_mate_panel.messages);
        let Some(before_seq) = oldest_seq(&combined) else {
            self.first_mate_panel.has_more_history = false;
            cx.notify();
            return;
        };
        self.first_mate_panel.loading_history = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (events, has_more) = cx
                .background_executor()
                .spawn(async move { core_client::first_mate_history(before_seq, 60) })
                .await;
            let _ = this.update(cx, |w, cx| {
                w.first_mate_panel.loading_history = false;
                if !events.is_empty() {
                    w.first_mate_panel.older_messages =
                        merge_messages(&w.first_mate_panel.older_messages, &events);
                }
                w.first_mate_panel.has_more_history = has_more && !events.is_empty();
                cx.notify();
            });
        })
        .detach();
    }

    fn on_first_mate_full_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                self.close_first_mate_chat(window, cx);
            }
            return;
        }

        // Delegate `/ @ #` menu navigation to the shared handler.
        self.on_first_mate_panel_key_down(e, window, cx);
    }

    /// Full-window First Mate conversation page body rendered in the center column.
    pub(super) fn render_first_mate_full_chat(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.first_mate_panel.full_scroll_bottom_next {
            self.first_mate_panel.full_scroll_bottom_next = false;
            self.first_mate_panel.full_scroll.scroll_to_bottom();
        }

        let lang = self.first_mate_lang();
        let surface_bg = theme::rgb(theme::bg());
        let status_strip = self.render_full_chat_status_strip(lang, cx);
        let warning = self.render_panel_warning();
        let timeline = self.render_full_chat_timeline(lang, cx);
        let composer = self.render_full_chat_composer(lang, surface_bg, cx);

        div()
            .id("first-mate-full-chat")
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(surface_bg)
            .font_family(SYSTEM)
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(Self::on_first_mate_full_key_down))
            .child(status_strip)
            .when_some(warning, |d, w| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(24.))
                        .pt(px(10.))
                        .child(div().w_full().max_w(px(780.)).mx_auto().child(w)),
                )
            })
            .child(timeline)
            .child(composer)
            .into_any_element()
    }

    fn render_full_chat_status_strip(&self, lang: Lang, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (status, colour) = self.first_mate_status();
        let fm_enabled = self.first_mate.as_ref().is_some_and(|f| f.enabled);
        let fm_busy = fm_enabled && self.first_mate.as_ref().is_some_and(|f| f.activity == "thinking");
        let core_online = self.first_mate.is_some();
        let waiting_count = self.cards.iter().filter(|c| c.needs_user()).count();
        let total_pending = self.cards.len();
        let filtering = self.first_mate_panel.filtering_todos;
        let docs_open = self.browser_on_screen();

        let dot = if fm_busy {
            svg()
                .path(icon("spinner-arc"))
                .size(px(10.))
                .flex_none()
                .text_color(tokens::running())
                .with_transformation(Transformation::rotate(percentage(
                    self.spin_phase as f32 / SPIN_STEPS as f32,
                )))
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

        let docs_label = if lang.is_zh() { "文档" } else { "Docs" };

        div()
            .flex_none()
            .px(px(20.))
            .py(px(8.))
            .border_b_1()
            .border_color(tokens::hairline())
            .bg(tokens::sidebar_tint())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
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
            .when(core_online && !fm_enabled, |d| {
                d.child(
                    action_pill("fm-full-turn-on", "power", lang.turn_on(), tokens::accent(), false)
                        .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.turn_on_first_mate(cx))),
                )
            })
            .when(fm_busy, |d| {
                d.child(
                    action_pill("fm-full-stop", "square", lang.stop(), tokens::ink(), false)
                        .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.stop_first_mate(cx))),
                )
            })
            .child(
                action_pill(
                    "fm-full-filter-todos",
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
            .child(
                action_pill(
                    "fm-full-docs",
                    "file-text",
                    docs_label,
                    if docs_open { tokens::accent() } else { tokens::ink_dim() },
                    docs_open,
                )
                .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_first_mate_docs(window, cx);
                })),
            )
            .child(
                div()
                    .id("fm-full-close")
                    .size(px(24.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                        w.close_first_mate_chat(window, cx);
                    }))
                    .child(glyph("x", 12., tokens::ink_faint())),
            )
            .into_any_element()
    }

    fn render_full_chat_timeline(&self, lang: Lang, cx: &mut Context<Self>) -> gpui::AnyElement {
        let merged = merge_messages(&self.first_mate_panel.older_messages, &self.first_mate_panel.messages);
        let source_labels = self.live_card_source_labels();
        let fm_enabled = self.first_mate.as_ref().is_some_and(|f| f.enabled);
        let fm_busy = fm_enabled && self.first_mate.as_ref().is_some_and(|f| f.activity == "thinking");
        let all_items = build_full_timeline(&merged, &self.cards, &source_labels, fm_busy);
        let items = if self.first_mate_panel.filtering_todos {
            filter_pending_todos(&all_items, &self.cards)
        } else {
            all_items
        };
        let can_load_more = !self.first_mate_panel.filtering_todos
            && self.first_mate_panel.has_more_history
            && oldest_seq(&merged).is_some();
        let now = fleet::now();
        let fm_dir = first_mate_dir();

        let mut content = div()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(10.));

        if can_load_more {
            let loading = self.first_mate_panel.loading_history;
            let label = if loading {
                if lang.is_zh() { "正在加载更早的消息…" } else { "Loading earlier messages…" }
            } else if lang.is_zh() {
                "加载更早的消息"
            } else {
                "Load earlier messages"
            };
            content = content.child(
                div()
                    .w_full()
                    .pb(px(4.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("fm-load-earlier")
                            .px(px(12.))
                            .py(px(5.))
                            .rounded_full()
                            .border_1()
                            .border_color(tokens::hairline())
                            .bg(tokens::sidebar_tint())
                            .text_size(px(11.))
                            .text_color(tokens::ink_dim())
                            .when(!loading, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(tokens::row_hover()).text_color(tokens::ink()))
                                    .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                        w.load_earlier_first_mate_history(cx);
                                    }))
                            })
                            .when(loading, |d| d.opacity(0.6))
                            .child(label),
                    ),
            );
        }

        if items.is_empty() {
            let empty_msg = if self.first_mate_panel.filtering_todos {
                lang.no_todos()
            } else if fm_enabled {
                lang.nothing_said()
            } else {
                lang.first_mate_off()
            };
            content = content.child(
                div()
                    .py(px(48.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .child(glyph("ship-wheel", 24., tokens::alpha(tokens::accent(), 0.7)))
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(tokens::ink_dim())
                            .child(empty_msg),
                    ),
            );
        } else {
            for (idx, item) in items.iter().enumerate() {
                let top_gap = idx > 0 && item.starts_section();
                content = content.child(
                    div()
                        .when(top_gap, |d| d.pt(px(8.)))
                        .child(self.render_full_chat_item(item, &source_labels, &fm_dir, now, lang, cx)),
                );
            }
        }

        div()
            .id("first-mate-full-timeline")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.first_mate_panel.full_scroll)
            .px(px(24.))
            .py(px(18.))
            .child(content)
            .into_any_element()
    }

    fn render_full_chat_item(
        &self,
        item: &ChatItem,
        source_labels: &HashMap<String, String>,
        fm_dir: &Path,
        now: f64,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match &item.kind {
            ChatItemKind::User(text) => div()
                .flex()
                .flex_row()
                .justify_end()
                .pl(px(80.))
                .child(
                    div()
                        .px(px(14.))
                        .py(px(9.))
                        .rounded(px(13.))
                        .bg(tokens::alpha(tokens::accent(), 0.16))
                        .border_1()
                        .border_color(tokens::alpha(tokens::accent(), 0.30))
                        .text_size(px(13.))
                        .line_height(px(19.5))
                        .text_color(tokens::ink())
                        .child(text.clone()),
                )
                .into_any_element(),

            ChatItemKind::Assistant(text) => {
                let blocks = parse_markdown_blocks(text);
                let doc_refs = referenced_markdown_files(text, fm_dir);

                let mut col = div().flex().flex_col().gap(px(8.));
                for (bi, block) in blocks.iter().enumerate() {
                    col = col.child(self.render_markdown_block(&item.id, bi, block, lang, cx));
                }

                if !doc_refs.is_empty() {
                    let mut chips = div().pt(px(2.)).flex().flex_row().flex_wrap().gap(px(6.));
                    for (di, rel) in doc_refs.into_iter().enumerate() {
                        let open_rel = rel.clone();
                        chips = chips.child(
                            div()
                                .id(SharedString::from(format!("fm-doc-chip-{}-{di}", item.id)))
                                .px(px(9.))
                                .py(px(3.))
                                .rounded_full()
                                .bg(tokens::alpha(tokens::accent(), 0.10))
                                .border_1()
                                .border_color(tokens::alpha(tokens::accent(), 0.30))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.18)))
                                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                    w.open_first_mate_doc(open_rel.clone(), cx);
                                }))
                                .child(glyph("file-text", 10., tokens::accent()))
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens::ink())
                                        .child(format!("{rel} ↗")),
                                ),
                        );
                    }
                    col = col.child(chips);
                }

                col.into_any_element()
            }

            ChatItemKind::ToolGroup(group) => self.render_tool_group(group, lang, cx),

            ChatItemKind::Thinking(text) => {
                let is_open = self.first_mate_panel.expanded_thinking.contains(&item.id);
                let toggle_id = item.id.clone();
                let preview = text.lines().next().unwrap_or(text.as_str()).trim().to_string();
                let label = if lang.is_zh() { "思考" } else { "Thinking" };

                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(SharedString::from(format!("fm-think-{}", item.id)))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(tokens::row_hover()))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                if !w.first_mate_panel.expanded_thinking.remove(&toggle_id) {
                                    w.first_mate_panel.expanded_thinking.insert(toggle_id.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path(icon("chevron-right"))
                                    .size(px(10.))
                                    .flex_none()
                                    .text_color(tokens::ink_faint())
                                    .with_transformation(Transformation::rotate(percentage(
                                        if is_open { 0.25 } else { 0.0 },
                                    ))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens::ink_faint())
                                    .child(label),
                            )
                            .when(!is_open, |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .one_line()
                                        .text_size(px(11.))
                                        .text_color(tokens::ink_faint())
                                        .child(preview),
                                )
                            }),
                    )
                    .when(is_open, |d| {
                        d.child(
                            div()
                                .ml(px(16.))
                                .pl(px(10.))
                                .border_l_2()
                                .border_color(tokens::hairline())
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .text_color(tokens::ink_dim())
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }

            ChatItemKind::Note(text) => {
                let display = if text == "Stopped with an error" {
                    lang.stopped_with_error().to_string()
                } else {
                    text.clone()
                };
                div()
                    .text_size(px(11.5))
                    .line_height(px(17.))
                    .text_color(tokens::ink_dim())
                    .child(display)
                    .into_any_element()
            }

            ChatItemKind::Brief(text) => {
                let mut lines = text.lines();
                let title = lines.next().unwrap_or("").to_string();
                let rest: Vec<String> = lines.map(str::to_string).collect();
                let mut box_el = div()
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(tokens::sidebar_tint())
                    .border_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(glyph("ship-wheel", 11., tokens::accent()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens::ink())
                                    .child(title),
                            ),
                    );
                for line in rest {
                    box_el = box_el.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.5))
                            .text_color(tokens::ink_dim())
                            .child(line),
                    );
                }
                box_el.into_any_element()
            }

            ChatItemKind::Decision(options) => {
                let waiting_card = self.cards.iter().find(|c| {
                    c.pane_session_key == FIRST_MATE_SESSION
                        && (c.options == *options || c.labels == *options)
                });
                let mut row = div().pt(px(2.)).flex().flex_row().flex_wrap().gap(px(6.));
                for (idx, opt) in options.iter().enumerate() {
                    let live_id = waiting_card.map(|c| c.id.clone());
                    let primary = live_id.is_some() && idx == 0;
                    let mut chip = div()
                        .id(SharedString::from(format!("fm-full-decision-{}-{idx}", item.id)))
                        .px(px(11.))
                        .py(px(5.))
                        .rounded_full()
                        .text_size(px(11.5))
                        .font_weight(if primary { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .when(primary, |d| d.bg(tokens::accent()).text_color(gpui::rgb(0x0b1215)))
                        .when(!primary && live_id.is_some(), |d| {
                            d.bg(tokens::row_hover())
                                .border_1()
                                .border_color(tokens::hairline())
                                .text_color(tokens::ink())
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

            ChatItemKind::Event { headline, full, style } => {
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
                            .id(SharedString::from(format!("fm-full-ev-{}", item.id)))
                            .cursor_pointer()
                            .rounded(px(7.))
                            .px(px(6.))
                            .py(px(4.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .hover(|s| s.bg(tokens::row_hover()))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                w.toggle_expanded(toggle_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .size(px(20.))
                                    .rounded_full()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(tokens::alpha(tint, 0.16))
                                    .child(glyph(icon_name, 10., tint)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .one_line()
                                    .text_size(px(12.))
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
                                        .text_size(px(10.5))
                                        .text_color(tokens::ink_faint())
                                        .child(stamp),
                                )
                            })
                            .child(
                                svg()
                                    .path(icon("chevron-down"))
                                    .size(px(10.))
                                    .flex_none()
                                    .text_color(tokens::ink_faint())
                                    .with_transformation(Transformation::rotate(percentage(
                                        if is_open { 0.5 } else { 0.0 },
                                    ))),
                            ),
                    )
                    .when(is_open, |d| {
                        d.child(
                            div()
                                .ml(px(28.))
                                .p(px(10.))
                                .rounded(px(8.))
                                .bg(tokens::sidebar_tint())
                                .border_1()
                                .border_color(tokens::hairline())
                                .font_family(MONO)
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(tokens::ink_dim())
                                .child(full.clone()),
                        )
                    })
                    .into_any_element()
            }

            ChatItemKind::Card(entry) => {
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
                    .py(px(2.))
                    .one_line()
                    .text_size(px(11.))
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

    fn render_tool_group(&self, group: &ToolGroup, lang: Lang, cx: &mut Context<Self>) -> gpui::AnyElement {
        let foldable = group.is_foldable();
        let is_open = foldable && self.first_mate_panel.expanded_tool_groups.contains(&group.key);
        let group_key = group.key;
        let has_error = group.is_error();

        let lead = if group.is_live {
            svg()
                .path(icon("spinner-arc"))
                .size(px(10.))
                .flex_none()
                .text_color(tokens::running())
                .with_transformation(Transformation::rotate(percentage(
                    self.spin_phase as f32 / SPIN_STEPS as f32,
                )))
                .into_any_element()
        } else if foldable {
            svg()
                .path(icon("chevron-right"))
                .size(px(10.))
                .flex_none()
                .text_color(if has_error { tokens::danger() } else { tokens::ink_faint() })
                .with_transformation(Transformation::rotate(percentage(if is_open { 0.25 } else { 0.0 })))
                .into_any_element()
        } else {
            div()
                .size(px(5.))
                .rounded_full()
                .flex_none()
                .bg(if has_error { tokens::danger() } else { tokens::ink_faint() })
                .into_any_element()
        };

        let summary = group.summary_label(lang);
        let detail = group.latest_detail().map(str::to_string);

        let mut header = div()
            .id(SharedString::from(format!("fm-tg-{}", group.key)))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(if has_error {
                tokens::alpha(tokens::danger(), 0.08)
            } else {
                tokens::sidebar_tint()
            })
            .border_1()
            .border_color(if has_error {
                tokens::alpha(tokens::danger(), 0.30)
            } else {
                tokens::hairline()
            })
            .flex()
            .flex_row()
            .items_center()
            .gap(px(7.))
            .child(lead)
            .child(
                div()
                    .flex_none()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if has_error { tokens::danger() } else { tokens::ink_dim() })
                    .child(summary),
            )
            .when_some(detail.filter(|_| !is_open), |d, det| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .one_line()
                        .font_family(MONO)
                        .text_size(px(10.5))
                        .text_color(tokens::ink_faint())
                        .child(det),
                )
            });

        if foldable {
            header = header
                .cursor_pointer()
                .hover(|s| s.bg(tokens::row_hover()))
                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                    if !w.first_mate_panel.expanded_tool_groups.remove(&group_key) {
                        w.first_mate_panel.expanded_tool_groups.insert(group_key);
                    }
                    cx.notify();
                }));
        }

        let mut col = div().flex().flex_col().gap(px(4.)).child(header);

        if is_open {
            let mut details = div()
                .ml(px(14.))
                .pl(px(10.))
                .border_l_2()
                .border_color(tokens::hairline())
                .flex()
                .flex_col()
                .gap(px(3.));
            for call in &group.calls {
                let name = if call.count > 1 {
                    format!("{} ×{}", call.tool, call.count)
                } else {
                    call.tool.clone()
                };
                details = details.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap(px(8.))
                        .font_family(MONO)
                        .text_size(px(10.5))
                        .line_height(px(15.5))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if call.is_error { tokens::danger() } else { tokens::ink_dim() })
                                .child(name),
                        )
                        .when_some(call.detail.as_deref().map(str::trim).filter(|s| !s.is_empty()), |d, det| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(if call.is_error { tokens::danger() } else { tokens::ink_faint() })
                                    .child(det.to_string()),
                            )
                        }),
                );
            }
            col = col.child(details);
        }

        col.into_any_element()
    }

    fn render_markdown_block(
        &self,
        item_id: &str,
        block_idx: usize,
        block: &MdBlock,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match block {
            MdBlock::Heading { level, text } => {
                let (size, lh, pt) = match level {
                    1 => (18.0, 25.0, 6.0),
                    2 => (15.5, 22.0, 5.0),
                    3 => (14.0, 20.0, 4.0),
                    _ => (13.0, 19.0, 2.0),
                };
                div()
                    .pt(px(pt))
                    .text_size(px(size))
                    .line_height(px(lh))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::ink())
                    .child(text.clone())
                    .into_any_element()
            }

            MdBlock::Paragraph(text) => div()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(tokens::ink())
                .child(text.clone())
                .into_any_element(),

            MdBlock::CodeBlock { lang: code_lang, code } => {
                let copy_key = format!("{item_id}:code:{block_idx}");
                let copied = self.first_mate_panel.copied_code_key.as_deref() == Some(copy_key.as_str());
                let code_to_copy = code.clone();
                let copy_label = if copied {
                    if lang.is_zh() { "已复制" } else { "Copied" }
                } else if lang.is_zh() {
                    "复制"
                } else {
                    "Copy"
                };

                div()
                    .rounded(px(8.))
                    .bg(tokens::sidebar_tint())
                    .border_1()
                    .border_color(tokens::hairline())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(5.))
                            .border_b_1()
                            .border_color(tokens::hairline())
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .font_family(MONO)
                                    .text_size(px(10.))
                                    .text_color(tokens::ink_faint())
                                    .child(code_lang.clone().unwrap_or_else(|| "text".into())),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id(SharedString::from(format!("fm-code-copy-{item_id}-{block_idx}")))
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(tokens::row_hover()))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if copied { tokens::running() } else { tokens::ink_dim() })
                                    .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(code_to_copy.clone()));
                                        w.first_mate_panel.copied_code_key = Some(copy_key.clone());
                                        cx.notify();
                                    }))
                                    .child(copy_label),
                            ),
                    )
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .font_family(MONO)
                            .text_size(px(11.5))
                            .line_height(px(17.5))
                            .text_color(tokens::ink())
                            .child(code.clone()),
                    )
                    .into_any_element()
            }

            MdBlock::BulletList(items) => {
                let mut col = div().flex().flex_col().gap(px(4.)).pl(px(4.));
                for item in items {
                    let marker = match item.checked {
                        Some(true) => div()
                            .w(px(16.))
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(tokens::running())
                            .child("☑")
                            .into_any_element(),
                        Some(false) => div()
                            .w(px(16.))
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(tokens::ink_faint())
                            .child("☐")
                            .into_any_element(),
                        None => div()
                            .w(px(14.))
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(tokens::ink_faint())
                            .child("•")
                            .into_any_element(),
                    };
                    col = col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(6.))
                            .child(marker)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .line_height(px(19.5))
                                    .text_color(if item.checked == Some(true) {
                                        tokens::ink_dim()
                                    } else {
                                        tokens::ink()
                                    })
                                    .child(item.text.clone()),
                            ),
                    );
                }
                col.into_any_element()
            }

            MdBlock::OrderedList(items) => {
                let mut col = div().flex().flex_col().gap(px(4.)).pl(px(4.));
                for (num, text) in items {
                    col = col.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w(px(18.))
                                    .flex_none()
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .line_height(px(19.5))
                                    .text_color(tokens::ink_faint())
                                    .child(format!("{num}.")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .line_height(px(19.5))
                                    .text_color(tokens::ink())
                                    .child(text.clone()),
                            ),
                    );
                }
                col.into_any_element()
            }

            MdBlock::Blockquote(text) => div()
                .pl(px(12.))
                .py(px(3.))
                .border_l_2()
                .border_color(tokens::alpha(tokens::accent(), 0.50))
                .text_size(px(12.5))
                .line_height(px(19.))
                .text_color(tokens::ink_dim())
                .child(text.clone())
                .into_any_element(),

            MdBlock::Table { headers, rows } => {
                let col_count = headers
                    .len()
                    .max(rows.iter().map(Vec::len).max().unwrap_or(0))
                    .max(1);
                let mut table = div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(tokens::hairline())
                    .overflow_hidden()
                    .flex()
                    .flex_col();

                let mut head_row = div()
                    .bg(tokens::sidebar_tint())
                    .border_b_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_row();
                for c in 0..col_count {
                    let text = headers.get(c).cloned().unwrap_or_default();
                    head_row = head_row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens::ink())
                            .child(text),
                    );
                }
                table = table.child(head_row);

                for (ri, r) in rows.iter().enumerate() {
                    let mut row_el = div()
                        .flex()
                        .flex_row()
                        .when(ri > 0, |d| d.border_t_1().border_color(tokens::hairline()));
                    for c in 0..col_count {
                        let text = r.get(c).cloned().unwrap_or_default();
                        row_el = row_el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(tokens::ink_dim())
                                .child(text),
                        );
                    }
                    table = table.child(row_el);
                }

                table.into_any_element()
            }

            MdBlock::ThematicBreak => div()
                .my(px(4.))
                .h(px(1.))
                .w_full()
                .bg(tokens::hairline())
                .into_any_element(),
        }
    }

    fn render_full_chat_composer(
        &self,
        lang: Lang,
        surface_bg: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .flex_none()
            .w_full()
            .bg(tokens::sidebar_tint())
            .border_t_1()
            .border_color(tokens::hairline())
            .px(px(12.))
            .child(
                div()
                    .w_full()
                    .max_w(px(804.))
                    .mx_auto()
                    .child(self.render_panel_composer(lang, surface_bg, cx)),
            )
            .into_any_element()
    }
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
    fn merge_messages_dedupes_and_tracks_oldest_seq() {
        let older = vec![msg(5, "user", Some("hi")), msg(10, "assistant", Some("old"))];
        let newer = vec![msg(10, "assistant", Some("updated")), msg(12, "user", Some("next"))];
        let merged = merge_messages(&older, &newer);
        assert_eq!(merged.len(), 3);
        assert_eq!(oldest_seq(&merged), Some(5));
        assert_eq!(merged[1].text.as_deref(), Some("updated"));
        assert_eq!(merged[2].seq, 12);
    }

    #[test]
    fn builds_foldable_tool_groups_and_preserves_single_tools() {
        let mut t1 = msg(1, "tool", None);
        t1.tool = Some("Read".into());
        t1.detail = Some("standing-orders.md".into());

        let a1 = msg(2, "assistant", Some("Read standing orders."));

        let mut t2 = msg(3, "tool", None);
        t2.tool = Some("Bash".into());
        t2.detail = Some("git status".into());

        let mut t3 = msg(4, "tool", None);
        t3.tool = Some("Bash".into());
        t3.detail = Some("cargo test".into());
        t3.is_error = true;

        let items = build_full_timeline(&[t1, a1, t2, t3], &[], &HashMap::new(), true);
        assert_eq!(items.len(), 3);

        match &items[0].kind {
            ChatItemKind::ToolGroup(g) => {
                assert!(!g.is_foldable());
                assert!(!g.is_live);
                assert_eq!(g.summary_label(Lang::En), "Read");
                assert_eq!(g.latest_detail(), Some("standing-orders.md"));
            }
            other => panic!("expected tool group, got {other:?}"),
        }
        assert_eq!(items[1].kind, ChatItemKind::Assistant("Read standing orders.".into()));
        match &items[2].kind {
            ChatItemKind::ToolGroup(g) => {
                assert!(g.is_foldable());
                assert!(g.is_live);
                assert!(g.is_error());
                assert_eq!(g.total_count(), 2);
                assert_eq!(g.summary_label(Lang::En), "Bash ×2");
                assert_eq!(g.latest_detail(), Some("cargo test"));
            }
            other => panic!("expected trailing live tool group, got {other:?}"),
        }
    }

    #[test]
    fn keeps_only_latest_decision_and_filters_pending_todos() {
        let mut d1 = msg(1, "decision", Some("A · B"));
        d1.options = vec!["A".into(), "B".into()];
        let mut d2 = msg(2, "decision", Some("C · D"));
        d2.options = vec!["C".into(), "D".into()];

        let mut c1 = msg(3, "card", Some("Approve deploy?"));
        c1.card_id = Some("card-1".into());
        c1.card_kind = Some("approval".into());
        c1.state = Some("pending".into());
        c1.source = Some(TimelineCardSource { pane: FIRST_MATE_SESSION.into(), label: "First Mate".into() });

        let live = Card {
            id: "card-1".into(),
            kind: "approval".into(),
            pane_session_key: FIRST_MATE_SESSION.into(),
            message: "Approve deploy?".into(),
            labels: vec!["Approve".into(), "Cancel".into()],
            ..Default::default()
        };

        let items = build_full_timeline(&[d1, d2, c1], std::slice::from_ref(&live), &HashMap::new(), false);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, ChatItemKind::Decision(vec!["C".into(), "D".into()]));

        let todos = filter_pending_todos(&items, std::slice::from_ref(&live));
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].id, "card:card-1");
    }

    #[test]
    fn parses_markdown_blocks_fully() {
        let md = "\
# Plan

Intro paragraph line 1
line 2

- [x] Done task
- [ ] Pending task
- Plain item

1. First step
2. Second step

> Important quote

```rust
fn main() {}
```

| Repo | Status |
| --- | --- |
| seahelm | ready |

---
";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(
            blocks,
            vec![
                MdBlock::Heading { level: 1, text: "Plan".into() },
                MdBlock::Paragraph("Intro paragraph line 1\nline 2".into()),
                MdBlock::BulletList(vec![
                    MdListItem { text: "Done task".into(), checked: Some(true) },
                    MdListItem { text: "Pending task".into(), checked: Some(false) },
                    MdListItem { text: "Plain item".into(), checked: None },
                ]),
                MdBlock::OrderedList(vec![
                    (1, "First step".into()),
                    (2, "Second step".into()),
                ]),
                MdBlock::Blockquote("Important quote".into()),
                MdBlock::CodeBlock { lang: Some("rust".into()), code: "fn main() {}".into() },
                MdBlock::Table {
                    headers: vec!["Repo".into(), "Status".into()],
                    rows: vec![vec!["seahelm".into(), "ready".into()]],
                },
                MdBlock::ThematicBreak,
            ]
        );
    }

    #[test]
    fn discovers_and_resolves_first_mate_markdown_docs() {
        let tmp = std::env::temp_dir().join(format!("seahelm-fm-chat-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("plans")).unwrap();
        std::fs::create_dir_all(tmp.join(".hidden")).unwrap();
        std::fs::write(tmp.join("standing-orders.md"), "# Orders").unwrap();
        std::fs::write(tmp.join("plans/cross-repo.md"), "# Plan").unwrap();
        std::fs::write(tmp.join("CLAUDE.md"), "system").unwrap();
        std::fs::write(tmp.join(".hidden/secret.md"), "hidden").unwrap();

        let listed = list_markdown_files(&tmp);
        assert_eq!(listed, vec!["standing-orders.md", "plans/cross-repo.md"]);

        let reply = "Updated `plans/cross-repo.md` and checked standing-orders.md (ignoring missing.md).";
        let refs = referenced_markdown_files(reply, &tmp);
        assert_eq!(refs, vec!["plans/cross-repo.md", "standing-orders.md"]);

        let abs = tmp.join("plans/cross-repo.md").to_string_lossy().into_owned();
        assert_eq!(resolve_markdown_path(&abs, &tmp), Some("plans/cross-repo.md".into()));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
