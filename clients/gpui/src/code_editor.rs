//! Editable, line-numbered code & text view for Browser file tabs, aligned
//! with the macOS AppKit client's `CodeEditorView` + `ExternalChangeBanner`.
//!
//! Virtualized by constant-height unwrapped rows so multi-thousand-line files
//! only shape and paint the ~40–60 lines currently in the viewport. Supports
//! platform IME composition (`EntityInputHandler`), mouse click/double-click/
//! drag selection, clipboard, undo/redo, auto-indent, Tab/Shift+Tab block
//! indentation, lightweight syntax highlighting, Markdown preview toggle,
//! scoped `Ctrl+S` / `Cmd+S` save (never stealing `Ctrl+S` or `Esc` from
//! terminal panes), and on-disk external change detection (`ExternalChange`).

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    actions, div, fill, img, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem,
    ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontStyle, FontWeight, GlobalElementId, Hsla,
    Image, ImageFormat, InspectorElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, PaintQuad, Pixels, Point, ScrollDelta, ScrollEvent,
    ShapedLine, SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};

use crate::theme;
use crate::tokens::{self, MONO, SYSTEM};
use crate::worktree_git::{self as wg, FileStamp, LoadedText};

const CONTEXT: &str = "CodeEditor";
const PREVIEW_CONTEXT: &str = "CodeEditorPreview";

const FONT_SIZE: f32 = 12.0;
const LINE_H: f32 = 18.0;
const PAD_Y: f32 = 6.0;
const PAD_X: f32 = 10.0;
const TAB_STOP: usize = 4;
const UNDO_MAX: usize = 200;
const WATCH_INTERVAL: Duration = Duration::from_millis(1500);

actions!(
    code_editor,
    [
        Backspace,
        Delete,
        DeleteWordBack,
        DeleteWordForward,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Newline,
        Indent,
        Outdent,
        Undo,
        Redo,
        Save
    ]
);

/// Register editor shortcuts strictly inside `CodeEditor` / `CodeEditorPreview`
/// key contexts so terminal panes keep bare `Ctrl+*` and `Esc` untouched.
pub fn bind_keys(cx: &mut App) {
    let mac = crate::platform::MAC;
    let m = |mac_key: &'static str, other_key: &'static str| if mac { mac_key } else { other_key };
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("shift-backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new(m("alt-backspace", "ctrl-backspace"), DeleteWordBack, Some(CONTEXT)),
        KeyBinding::new(m("alt-delete", "ctrl-delete"), DeleteWordForward, Some(CONTEXT)),
        KeyBinding::new("left", Left, Some(CONTEXT)),
        KeyBinding::new("right", Right, Some(CONTEXT)),
        KeyBinding::new("up", Up, Some(CONTEXT)),
        KeyBinding::new("down", Down, Some(CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("shift-up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("shift-down", SelectDown, Some(CONTEXT)),
        KeyBinding::new(m("alt-left", "ctrl-left"), WordLeft, Some(CONTEXT)),
        KeyBinding::new(m("alt-right", "ctrl-right"), WordRight, Some(CONTEXT)),
        KeyBinding::new(m("alt-shift-left", "ctrl-shift-left"), SelectWordLeft, Some(CONTEXT)),
        KeyBinding::new(m("alt-shift-right", "ctrl-shift-right"), SelectWordRight, Some(CONTEXT)),
        KeyBinding::new("home", Home, Some(CONTEXT)),
        KeyBinding::new("end", End, Some(CONTEXT)),
        KeyBinding::new("shift-home", SelectHome, Some(CONTEXT)),
        KeyBinding::new("shift-end", SelectEnd, Some(CONTEXT)),
        KeyBinding::new("pageup", PageUp, Some(CONTEXT)),
        KeyBinding::new("pagedown", PageDown, Some(CONTEXT)),
        KeyBinding::new("shift-pageup", SelectPageUp, Some(CONTEXT)),
        KeyBinding::new("shift-pagedown", SelectPageDown, Some(CONTEXT)),
        KeyBinding::new(m("cmd-a", "ctrl-a"), SelectAll, Some(CONTEXT)),
        KeyBinding::new(m("cmd-c", "ctrl-c"), Copy, Some(CONTEXT)),
        KeyBinding::new(m("cmd-x", "ctrl-x"), Cut, Some(CONTEXT)),
        KeyBinding::new(m("cmd-v", "ctrl-v"), Paste, Some(CONTEXT)),
        KeyBinding::new("enter", Newline, Some(CONTEXT)),
        KeyBinding::new("shift-enter", Newline, Some(CONTEXT)),
        KeyBinding::new("tab", Indent, Some(CONTEXT)),
        KeyBinding::new("shift-tab", Outdent, Some(CONTEXT)),
        KeyBinding::new(m("cmd-z", "ctrl-z"), Undo, Some(CONTEXT)),
        KeyBinding::new(m("cmd-shift-z", "ctrl-shift-z"), Redo, Some(CONTEXT)),
        KeyBinding::new(m("cmd-s", "ctrl-s"), Save, Some(CONTEXT)),
        KeyBinding::new(m("cmd-s", "ctrl-s"), Save, Some(PREVIEW_CONTEXT)),
    ];
    if crate::platform::MAC {
        bindings.extend([
            KeyBinding::new("cmd-left", Home, Some(CONTEXT)),
            KeyBinding::new("cmd-right", End, Some(CONTEXT)),
            KeyBinding::new("cmd-shift-left", SelectHome, Some(CONTEXT)),
            KeyBinding::new("cmd-shift-right", SelectEnd, Some(CONTEXT)),
            KeyBinding::new("cmd-up", DocStart, Some(CONTEXT)),
            KeyBinding::new("cmd-down", DocEnd, Some(CONTEXT)),
            KeyBinding::new("cmd-shift-up", SelectDocStart, Some(CONTEXT)),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, Some(CONTEXT)),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-y", Redo, Some(CONTEXT)),
            KeyBinding::new("ctrl-home", DocStart, Some(CONTEXT)),
            KeyBinding::new("ctrl-end", DocEnd, Some(CONTEXT)),
            KeyBinding::new("ctrl-shift-home", SelectDocStart, Some(CONTEXT)),
            KeyBinding::new("ctrl-shift-end", SelectDocEnd, Some(CONTEXT)),
        ]);
    }
    cx.bind_keys(bindings);
}

/// Port of macOS `ExternalChange` (`FileChangeWatcher.swift`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalChange {
    /// Unreadable, or on-disk text equals what the editor last saved/loaded.
    Ignore,
    /// Buffer is clean: reload disk text while preserving scroll position.
    Reload,
    /// Disk already matches the user's unsaved buffer: mark clean.
    Adopt,
    /// User has unsaved edits and disk changed underneath: show banner.
    Conflict,
}

impl ExternalChange {
    pub fn decide(disk: Option<&str>, buffer: &str, saved: &str) -> Self {
        let Some(disk) = disk.filter(|d| *d != saved) else {
            return Self::Ignore;
        };
        if disk == buffer {
            return Self::Adopt;
        }
        if buffer == saved {
            Self::Reload
        } else {
            Self::Conflict
        }
    }
}

#[derive(Clone)]
struct EditSnapshot {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
}

/// Tab-expanded display mapping for one line (`\t` -> spaces up to `TAB_STOP`).
struct ExpandedLine {
    display: String,
    /// Display byte offset for each raw byte offset `0..=raw.len()`.
    raw_to_disp: Vec<usize>,
    /// Raw byte offset for each display byte offset `0..=display.len()`.
    disp_to_raw: Vec<usize>,
}

fn expand_line_tabs(raw: &str) -> ExpandedLine {
    if !raw.contains('\t') {
        let identity: Vec<usize> = (0..=raw.len()).collect();
        return ExpandedLine {
            display: raw.to_string(),
            raw_to_disp: identity.clone(),
            disp_to_raw: identity,
        };
    }
    let mut display = String::with_capacity(raw.len() + 16);
    let mut raw_to_disp = vec![0usize; raw.len() + 1];
    let mut disp_to_raw = Vec::with_capacity(raw.len() + 17);
    let mut col = 0usize;
    for (raw_idx, ch) in raw.char_indices() {
        let disp_start = display.len();
        for b in 0..ch.len_utf8() {
            raw_to_disp[raw_idx + b] = disp_start;
        }
        if ch == '\t' {
            let spaces = TAB_STOP - (col % TAB_STOP);
            for _ in 0..spaces {
                disp_to_raw.push(raw_idx);
                display.push(' ');
            }
            col += spaces;
        } else {
            for _ in 0..ch.len_utf8() {
                disp_to_raw.push(raw_idx);
            }
            display.push(ch);
            col += char_cols(ch);
        }
    }
    raw_to_disp[raw.len()] = display.len();
    disp_to_raw.push(raw.len());
    ExpandedLine {
        display,
        raw_to_disp,
        disp_to_raw,
    }
}

fn char_cols(ch: char) -> usize {
    if ch == '\t' {
        TAB_STOP
    } else if ch as u32 >= 0x1100
        && (('\u{1100}'..='\u{115f}').contains(&ch)
            || ('\u{2e80}'..='\u{a4cf}').contains(&ch)
            || ('\u{ac00}'..='\u{d7a3}').contains(&ch)
            || ('\u{f900}'..='\u{faff}').contains(&ch)
            || ('\u{fe10}'..='\u{fe6f}').contains(&ch)
            || ('\u{ff00}'..='\u{ff60}').contains(&ch)
            || ('\u{ffe0}'..='\u{ffe6}').contains(&ch)
            || ('\u{1f300}'..='\u{1faff}').contains(&ch)
            || ('\u{20000}'..='\u{3ffff}').contains(&ch))
    {
        2
    } else {
        1
    }
}

fn line_display_cols(raw: &str) -> usize {
    let mut col = 0usize;
    for ch in raw.chars() {
        if ch == '\t' {
            col += TAB_STOP - (col % TAB_STOP);
        } else {
            col += char_cols(ch);
        }
    }
    col
}

fn compute_line_index(text: &str) -> (Vec<usize>, usize) {
    let mut starts = vec![0usize];
    let mut max_cols = 0usize;
    let mut prev = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            max_cols = max_cols.max(line_display_cols(&text[prev..i]));
            starts.push(i + 1);
            prev = i + 1;
        }
    }
    max_cols = max_cols.max(line_display_cols(&text[prev..]));
    (starts, max_cols)
}

struct CachedRow {
    line_idx: usize,
    expanded: ExpandedLine,
    shaped: ShapedLine,
}

pub struct CodeEditor {
    focus_handle: FocusHandle,
    worktree: String,
    rel_path: String,
    ext: String,
    content: String,
    saved_content: String,
    crlf: bool,
    disk_stamp: Option<FileStamp>,
    line_starts: Vec<usize>,
    max_line_cols: usize,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    goal_col: Option<usize>,
    scroll_y: f32,
    scroll_x: f32,
    keep_cursor_visible: bool,
    is_selecting: bool,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    is_previewing: bool,
    conflict_on_disk: bool,
    save_error: Option<String>,
    last_bounds: Option<Bounds<Pixels>>,
    last_code_bounds: Option<Bounds<Pixels>>,
    last_gutter_w: f32,
    last_cell_w: f32,
    last_rows: Vec<CachedRow>,
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CodeEditor {
    pub fn new(worktree: String, rel_path: String, loaded: LoadedText, cx: &mut Context<Self>) -> Self {
        let ext = rel_path
            .rsplit('/')
            .next()
            .and_then(|n| n.rsplit_once('.'))
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let (line_starts, max_line_cols) = compute_line_index(&loaded.text);
        let is_previewing = matches!(ext.as_str(), "svg" | "csv" | "tsv");
        let editor = Self {
            focus_handle: cx.focus_handle(),
            worktree: worktree.clone(),
            rel_path: rel_path.clone(),
            ext,
            saved_content: loaded.text.clone(),
            content: loaded.text,
            crlf: loaded.crlf,
            disk_stamp: loaded.stamp,
            line_starts,
            max_line_cols,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            goal_col: None,
            scroll_y: 0.0,
            scroll_x: 0.0,
            keep_cursor_visible: false,
            is_selecting: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            is_previewing,
            conflict_on_disk: false,
            save_error: None,
            last_bounds: None,
            last_code_bounds: None,
            last_gutter_w: 44.0,
            last_cell_w: 7.2,
            last_rows: Vec::new(),
        };
        Self::spawn_disk_watcher(worktree, rel_path, cx);
        editor
    }

    fn spawn_disk_watcher(worktree: String, rel_path: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_INTERVAL).await;
                let Ok(known_stamp) = this.read_with(cx, |e, _| e.disk_stamp) else {
                    break;
                };
                let wt = worktree.clone();
                let rel = rel_path.clone();
                let changed = cx
                    .background_executor()
                    .spawn(async move {
                        let p = wg::join_rel(&wt, &rel);
                        let now = wg::file_stamp(&p);
                        if now == known_stamp {
                            None
                        } else {
                            Some((now, wg::read_disk_text(&wt, &rel)))
                        }
                    })
                    .await;
                if let Some((new_stamp, disk)) = changed {
                    let alive = this.update(cx, |e, cx| {
                        e.disk_stamp = new_stamp;
                        e.apply_disk_change(disk, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
    }

    pub fn is_dirty(&self) -> bool {
        self.content != self.saved_content
    }

    pub fn is_previewable(&self) -> bool {
        matches!(self.ext.as_str(), "md" | "markdown" | "mdx" | "svg" | "csv" | "tsv")
    }

    pub fn is_previewing(&self) -> bool {
        self.is_previewing
    }

    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_previewable() {
            return;
        }
        self.is_previewing = !self.is_previewing;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Re-check the file on disk immediately (for example when re-selecting an
    /// already-open tab from the Files tree).
    pub fn check_disk_now(&mut self, cx: &mut Context<Self>) {
        let wt = self.worktree.clone();
        let rel = self.rel_path.clone();
        cx.spawn(async move |this, cx| {
            let disk = cx
                .background_executor()
                .spawn(async move { wg::read_disk_text(&wt, &rel) })
                .await;
            let _ = this.update(cx, |e, cx| {
                if let Some(ref d) = disk {
                    e.disk_stamp = d.stamp;
                }
                e.apply_disk_change(disk, cx);
            });
        })
        .detach();
    }

    fn apply_disk_change(&mut self, disk: Option<LoadedText>, cx: &mut Context<Self>) {
        let disk_str = disk.as_ref().map(|d| d.text.as_str());
        match ExternalChange::decide(disk_str, &self.content, &self.saved_content) {
            ExternalChange::Ignore => {}
            ExternalChange::Adopt => {
                if let Some(d) = disk {
                    self.crlf = d.crlf;
                }
                self.saved_content = self.content.clone();
                self.conflict_on_disk = false;
                cx.notify();
            }
            ExternalChange::Reload => {
                if let Some(d) = disk {
                    self.replace_from_disk(d, cx);
                }
            }
            ExternalChange::Conflict => {
                if !self.conflict_on_disk {
                    self.conflict_on_disk = true;
                    cx.notify();
                }
            }
        }
    }

    fn replace_from_disk(&mut self, loaded: LoadedText, cx: &mut Context<Self>) {
        self.crlf = loaded.crlf;
        self.disk_stamp = loaded.stamp;
        self.saved_content = loaded.text.clone();
        self.content = loaded.text;
        self.rebuild_line_index();
        let clamped = self.clamp_boundary(self.cursor_offset());
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.marked_range = None;
        self.conflict_on_disk = false;
        self.save_error = None;
        cx.notify();
    }

    fn reload_from_banner(&mut self, cx: &mut Context<Self>) {
        let wt = self.worktree.clone();
        let rel = self.rel_path.clone();
        cx.spawn(async move |this, cx| {
            let disk = cx
                .background_executor()
                .spawn(async move { wg::read_disk_text(&wt, &rel) })
                .await;
            let _ = this.update(cx, |e, cx| {
                if let Some(d) = disk {
                    e.replace_from_disk(d, cx);
                } else {
                    e.conflict_on_disk = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Persist the current buffer to disk (`Ctrl+S` / `Cmd+S` or toolbar Save).
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.is_dirty() && self.save_error.is_none() {
            return;
        }
        match wg::save_file(&self.worktree, &self.rel_path, &self.content, self.crlf) {
            Ok(stamp) => {
                self.saved_content = self.content.clone();
                self.disk_stamp = stamp;
                self.conflict_on_disk = false;
                self.save_error = None;
            }
            Err(err) => {
                self.save_error = Some(err);
            }
        }
        cx.notify();
    }

    fn rebuild_line_index(&mut self) {
        let (starts, max_cols) = compute_line_index(&self.content);
        self.line_starts = starts;
        self.max_line_cols = max_cols;
    }

    fn clamp_boundary(&self, offset: usize) -> usize {
        let mut at = offset.min(self.content.len());
        while at > 0 && !self.content.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    fn line_count(&self) -> usize {
        self.line_starts.len().max(1)
    }

    fn line_range(&self, line_idx: usize) -> Range<usize> {
        let start = self.line_starts.get(line_idx).copied().unwrap_or(self.content.len());
        let end = self
            .line_starts
            .get(line_idx + 1)
            .map(|next| next.saturating_sub(1))
            .unwrap_or(self.content.len());
        start..end.max(start)
    }

    fn line_of_offset(&self, offset: usize) -> usize {
        let offset = offset.min(self.content.len());
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    fn col_of_offset(&self, offset: usize) -> usize {
        let line = self.line_of_offset(offset);
        let range = self.line_range(line);
        let end = offset.clamp(range.start, range.end);
        line_display_cols(&self.content[range.start..end])
    }

    fn offset_for_line_col(&self, line_idx: usize, target_col: usize) -> usize {
        let range = self.line_range(line_idx.min(self.line_count().saturating_sub(1)));
        let raw = &self.content[range.clone()];
        let mut col = 0usize;
        for (idx, ch) in raw.char_indices() {
            let w = if ch == '\t' {
                TAB_STOP - (col % TAB_STOP)
            } else {
                char_cols(ch)
            };
            if col + w > target_col {
                return range.start + idx;
            }
            col += w;
        }
        range.end
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn push_undo(&mut self) {
        let snap = EditSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        };
        if self.undo_stack.last().is_some_and(|last| last.content == snap.content) {
            return;
        }
        if self.undo_stack.len() >= UNDO_MAX {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    fn apply_edit(&mut self, range: Range<usize>, replacement: &str, cx: &mut Context<Self>) {
        self.push_undo();
        let start = self.clamp_boundary(range.start);
        let end = self.clamp_boundary(range.end).max(start);
        self.content.replace_range(start..end, replacement);
        self.rebuild_line_index();
        let cursor = start + replacement.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.goal_col = None;
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
        let offset = self.clamp_boundary(offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        if !keep_goal {
            self.goal_col = None;
        }
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
        let offset = self.clamp_boundary(offset);
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        if !keep_goal {
            self.goal_col = None;
        }
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn previous_char(&self, offset: usize) -> usize {
        let offset = self.clamp_boundary(offset);
        self.content[..offset]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char(&self, offset: usize) -> usize {
        let offset = self.clamp_boundary(offset);
        self.content[offset..]
            .chars()
            .next()
            .map(|c| offset + c.len_utf8())
            .unwrap_or(self.content.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        let offset = self.clamp_boundary(offset);
        let mut chars = self.content[..offset].char_indices().rev().peekable();
        while chars.peek().is_some_and(|(_, c)| c.is_whitespace() && *c != '\n') {
            chars.next();
        }
        let Some((idx, first)) = chars.next() else {
            return 0;
        };
        if first == '\n' {
            return idx;
        }
        let is_word = is_ident_char(first);
        let mut pos = idx;
        for (i, c) in chars {
            if c == '\n' || is_ident_char(c) != is_word {
                break;
            }
            pos = i;
        }
        pos
    }

    fn next_word(&self, offset: usize) -> usize {
        let offset = self.clamp_boundary(offset);
        let mut chars = self.content[offset..].char_indices().peekable();
        let Some((_, first)) = chars.peek().copied() else {
            return self.content.len();
        };
        if first == '\n' {
            return offset + 1;
        }
        if first.is_whitespace() {
            while let Some((_, c)) = chars.peek().copied() {
                if !c.is_whitespace() || c == '\n' {
                    break;
                }
                chars.next();
            }
        } else {
            let is_word = is_ident_char(first);
            while let Some((_, c)) = chars.peek().copied() {
                if c == '\n' || c.is_whitespace() || is_ident_char(c) != is_word {
                    break;
                }
                chars.next();
            }
        }
        chars.peek().map(|(i, _)| offset + *i).unwrap_or(self.content.len())
    }

    fn word_range_at(&self, offset: usize) -> Range<usize> {
        let offset = self.clamp_boundary(offset);
        let ch = self.content[offset..].chars().next().or_else(|| self.content[..offset].chars().next_back());
        let Some(ch) = ch else {
            return 0..0;
        };
        if ch == '\n' {
            return offset..offset;
        }
        let class = if ch.is_whitespace() {
            0u8
        } else if is_ident_char(ch) {
            1
        } else {
            2
        };
        let same = |c: char| -> bool {
            if c == '\n' {
                return false;
            }
            let k = if c.is_whitespace() {
                0
            } else if is_ident_char(c) {
                1
            } else {
                2
            };
            k == class
        };
        let mut start = offset;
        for (i, c) in self.content[..offset].char_indices().rev() {
            if !same(c) {
                break;
            }
            start = i;
        }
        let mut end = offset;
        for (i, c) in self.content[offset..].char_indices() {
            if !same(c) {
                break;
            }
            end = offset + i + c.len_utf8();
        }
        start..end
    }

    fn move_vertical(&mut self, delta_lines: isize, select: bool, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        let line = self.line_of_offset(cursor);
        let goal = self.goal_col.unwrap_or_else(|| self.col_of_offset(cursor));
        self.goal_col = Some(goal);
        let target_line = (line as isize + delta_lines).clamp(0, self.line_count().saturating_sub(1) as isize) as usize;
        let target = self.offset_for_line_col(target_line, goal);
        if select {
            self.select_to(target, true, cx);
        } else {
            self.move_to(target, true, cx);
        }
    }

    fn page_rows(&self) -> isize {
        let h = self
            .last_code_bounds
            .map(|b| f32::from(b.size.height))
            .unwrap_or(LINE_H * 25.0);
        ((h / LINE_H).floor() as isize - 2).max(1)
    }

    fn smart_home_target(&self, offset: usize) -> usize {
        let line = self.line_of_offset(offset);
        let range = self.line_range(line);
        let raw = &self.content[range.clone()];
        let indent_len = raw
            .char_indices()
            .find(|(_, c)| *c != ' ' && *c != '\t')
            .map(|(i, _)| i)
            .unwrap_or(raw.len());
        let first_non_ws = range.start + indent_len;
        if offset == first_non_ws {
            range.start
        } else {
            first_non_ws
        }
    }

    // --- Actions ---

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let cur = self.cursor_offset();
            if cur == 0 {
                return;
            }
            let prev = self.previous_char(cur);
            self.apply_edit(prev..cur, "", cx);
        } else {
            self.apply_edit(self.selected_range.clone(), "", cx);
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let cur = self.cursor_offset();
            if cur >= self.content.len() {
                return;
            }
            let next = self.next_char(cur);
            self.apply_edit(cur..next, "", cx);
        } else {
            self.apply_edit(self.selected_range.clone(), "", cx);
        }
    }

    fn delete_word_back(&mut self, _: &DeleteWordBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let cur = self.cursor_offset();
            if cur == 0 {
                return;
            }
            let prev = self.previous_word(cur);
            self.apply_edit(prev..cur, "", cx);
        } else {
            self.apply_edit(self.selected_range.clone(), "", cx);
        }
    }

    fn delete_word_forward(&mut self, _: &DeleteWordForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let cur = self.cursor_offset();
            if cur >= self.content.len() {
                return;
            }
            let next = self.next_word(cur);
            self.apply_edit(cur..next, "", cx);
        } else {
            self.apply_edit(self.selected_range.clone(), "", cx);
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_char(self.cursor_offset()), false, cx);
        } else {
            self.move_to(self.selected_range.start, false, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_char(self.selected_range.end), false, cx);
        } else {
            self.move_to(self.selected_range.end, false, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_char(self.cursor_offset()), false, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_char(self.cursor_offset()), false, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word(self.cursor_offset()), false, cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word(self.cursor_offset()), false, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_word(self.cursor_offset()), false, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_word(self.cursor_offset()), false, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-self.page_rows(), false, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(self.page_rows(), false, cx);
    }

    fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-self.page_rows(), true, cx);
    }

    fn select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(self.page_rows(), true, cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.smart_home_target(self.cursor_offset()), false, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.line_of_offset(self.cursor_offset());
        self.move_to(self.line_range(line).end, false, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.smart_home_target(self.cursor_offset()), false, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.line_of_offset(self.cursor_offset());
        self.select_to(self.line_range(line).end, false, cx);
    }

    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, false, cx);
    }

    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), false, cx);
    }

    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, false, cx);
    }

    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), false, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.apply_edit(self.selected_range.clone(), "", cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let clean = text.replace("\r\n", "\n").replace('\r', "\n");
            self.apply_edit(self.selected_range.clone(), &clean, cx);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.selected_range.start;
        let line = self.line_of_offset(start);
        let line_start = self.line_range(line).start;
        let indent: String = self.content[line_start..start]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let inserted = format!("\n{indent}");
        self.apply_edit(self.selected_range.clone(), &inserted, cx);
    }

    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.selected_range.clone();
        if !range.is_empty() && self.content[range.clone()].contains('\n') {
            self.indent_selected_lines(true, cx);
            return;
        }
        let col = self.col_of_offset(range.start);
        let spaces = TAB_STOP - (col % TAB_STOP);
        let pad = " ".repeat(spaces);
        self.apply_edit(range, &pad, cx);
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        self.indent_selected_lines(false, cx);
    }

    fn indent_selected_lines(&mut self, add: bool, cx: &mut Context<Self>) {
        let start_line = self.line_of_offset(self.selected_range.start);
        let end_offset = if self.selected_range.end > self.selected_range.start
            && self.content[..self.selected_range.end].ends_with('\n')
        {
            self.selected_range.end - 1
        } else {
            self.selected_range.end
        };
        let end_line = self.line_of_offset(end_offset);
        let block_start = self.line_range(start_line).start;
        let block_end = self.line_range(end_line).end;

        let mut out = String::new();
        let mut changed = false;
        let mut first_delta: isize = 0;
        let mut total_delta: isize = 0;
        for idx in start_line..=end_line {
            if idx > start_line {
                out.push('\n');
            }
            let r = self.line_range(idx);
            let line = &self.content[r];
            if add {
                out.push_str("    ");
                out.push_str(line);
                changed = true;
                if idx == start_line {
                    first_delta = 4;
                }
                total_delta += 4;
            } else if let Some(rest) = line.strip_prefix('\t') {
                out.push_str(rest);
                changed = true;
                if idx == start_line {
                    first_delta = -1;
                }
                total_delta -= 1;
            } else {
                let rm = line.bytes().take(TAB_STOP).take_while(|b| *b == b' ').count();
                out.push_str(&line[rm..]);
                if rm > 0 {
                    changed = true;
                    if idx == start_line {
                        first_delta = -(rm as isize);
                    }
                    total_delta -= rm as isize;
                }
            }
        }
        if !changed {
            return;
        }
        let old_sel = self.selected_range.clone();
        let rev = self.selection_reversed;
        self.push_undo();
        self.content.replace_range(block_start..block_end, &out);
        self.rebuild_line_index();
        let new_start = ((old_sel.start as isize + first_delta).max(block_start as isize)) as usize;
        let new_end = ((old_sel.end as isize + total_delta).max(new_start as isize)) as usize;
        self.selected_range = self.clamp_boundary(new_start)..self.clamp_boundary(new_end);
        self.selection_reversed = rev;
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        let Some(prev) = self.undo_stack.pop() else {
            return;
        };
        self.redo_stack.push(EditSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        });
        self.content = prev.content;
        self.rebuild_line_index();
        self.selected_range = prev.selected_range;
        self.selection_reversed = prev.selection_reversed;
        self.marked_range = None;
        self.goal_col = None;
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        self.undo_stack.push(EditSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        });
        self.content = next.content;
        self.rebuild_line_index();
        self.selected_range = next.selected_range;
        self.selection_reversed = next.selection_reversed;
        self.marked_range = None;
        self.goal_col = None;
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn save_action(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
    }

    // --- Mouse & Scrolling ---

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(code_bounds) = self.last_code_bounds else {
            return 0;
        };
        let rel_y = f32::from(position.y - code_bounds.top()) + self.scroll_y - PAD_Y;
        let line_idx = if rel_y < 0.0 {
            0
        } else {
            (rel_y / LINE_H).floor() as usize
        }
        .min(self.line_count().saturating_sub(1));

        let rel_x = (f32::from(position.x - code_bounds.left()) + self.scroll_x - PAD_X).max(0.0);
        let range = self.line_range(line_idx);
        if let Some(row) = self.last_rows.iter().find(|r| r.line_idx == line_idx) {
            let disp_idx = row
                .shaped
                .closest_index_for_x(px(rel_x))
                .min(row.expanded.display.len());
            let raw_local = row
                .expanded
                .disp_to_raw
                .get(disp_idx)
                .copied()
                .unwrap_or(range.len());
            return self.clamp_boundary(range.start + raw_local);
        }
        let approx_col = (rel_x / self.last_cell_w.max(1.0)).round() as usize;
        self.offset_for_line_col(line_idx, approx_col)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let offset = self.index_for_mouse_position(event.position);
        if event.click_count >= 2 {
            let word = self.word_range_at(offset);
            self.selected_range = word;
            self.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(offset, false, cx);
        } else {
            self.move_to(offset, false, cx);
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        if let Some(code_bounds) = self.last_code_bounds {
            let y = f32::from(event.position.y);
            let top = f32::from(code_bounds.top());
            let bottom = f32::from(code_bounds.bottom());
            if y < top {
                self.scroll_y = (self.scroll_y - LINE_H).max(0.0);
            } else if y > bottom {
                self.scroll_y = (self.scroll_y + LINE_H).min(self.max_scroll_y(f32::from(code_bounds.size.height)));
            }
        }
        let offset = self.index_for_mouse_position(event.position);
        self.select_to(offset, false, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_previewing {
            return;
        }
        let (mut dx, mut dy) = match event.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => (l.x * LINE_H * 2.0, l.y * LINE_H * 3.0),
        };
        if event.modifiers.shift && dx == 0.0 && dy != 0.0 {
            dx = dy;
            dy = 0.0;
        }
        let (vh, vw) = self
            .last_code_bounds
            .map(|b| (f32::from(b.size.height), f32::from(b.size.width)))
            .unwrap_or((400.0, 400.0));
        self.scroll_y = (self.scroll_y - dy).clamp(0.0, self.max_scroll_y(vh));
        self.scroll_x = (self.scroll_x - dx).clamp(0.0, self.max_scroll_x(vw));
        cx.notify();
    }

    fn max_scroll_y(&self, viewport_h: f32) -> f32 {
        let content_h = self.line_count() as f32 * LINE_H + PAD_Y * 2.0;
        (content_h - viewport_h).max(0.0)
    }

    fn max_scroll_x(&self, viewport_w: f32) -> f32 {
        let content_w = (self.max_line_cols + 6) as f32 * self.last_cell_w + PAD_X * 2.0;
        (content_w - viewport_w).max(0.0)
    }

    // --- UTF-16 <-> UTF-8 for EntityInputHandler ---

    fn offset_from_utf16(&self, utf16_target: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= utf16_target {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, utf8_target: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= utf8_target {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn x_for_offset_on_line(&self, line_idx: usize, offset: usize) -> f32 {
        let range = self.line_range(line_idx);
        let local = offset.clamp(range.start, range.end) - range.start;
        if let Some(row) = self.last_rows.iter().find(|r| r.line_idx == line_idx) {
            let disp = row.expanded.raw_to_disp.get(local).copied().unwrap_or(0);
            return f32::from(row.shaped.x_for_index(disp));
        }
        line_display_cols(&self.content[range.start..range.start + local]) as f32 * self.last_cell_w
    }

    // --- Banners & Markdown Preview ---

    fn conflict_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("editor-conflict-banner")
            .flex_none()
            .px(px(12.))
            .py(px(6.))
            .bg(tokens::alpha(tokens::attention(), 0.18))
            .border_b_1()
            .border_color(tokens::hairline())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .font_family(SYSTEM)
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens::ink())
                    .child("This file changed on disk."),
            )
            .child(
                div()
                    .id("editor-conflict-keep")
                    .px(px(8.))
                    .h(px(22.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(tokens::separator())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(tokens::ink())
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.conflict_on_disk = false;
                        cx.notify();
                    }))
                    .child("Keep My Edits"),
            )
            .child(
                div()
                    .id("editor-conflict-reload")
                    .px(px(8.))
                    .h(px(22.))
                    .rounded(px(5.))
                    .bg(tokens::accent())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(gpui::rgb(0xffffff))
                    .on_click(cx.listener(|e, _, _, cx| e.reload_from_banner(cx)))
                    .child("Reload"),
            )
    }

    fn save_error_banner(&self, err: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("editor-save-error")
            .flex_none()
            .px(px(12.))
            .py(px(6.))
            .bg(tokens::alpha(tokens::danger(), 0.16))
            .border_b_1()
            .border_color(tokens::hairline())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .font_family(SYSTEM)
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .text_color(tokens::ink())
                    .child(format!("Could not save file: {err}")),
            )
            .child(
                div()
                    .id("editor-save-error-dismiss")
                    .px(px(8.))
                    .h(px(22.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .hover(|s| s.bg(tokens::row_hover()).text_color(tokens::ink()))
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.save_error = None;
                        cx.notify();
                    }))
                    .child("Dismiss"),
            )
    }

    fn render_markdown_preview(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let blocks = parse_markdown_blocks(&self.content);
        let mut container = div()
            .id("browser-markdown-preview")
            .key_context(PREVIEW_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save_action))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .font_family(SYSTEM)
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(tokens::ink());

        let mut table_idx = 0usize;
        for block in blocks {
            match block {
                MdBlock::Heading(level, text) => {
                    let (sz, lh) = match level {
                        1 => (20.0, 28.0),
                        2 => (17.0, 24.0),
                        3 => (15.0, 22.0),
                        _ => (13.5, 20.0),
                    };
                    container = container.child(
                        div()
                            .mt(px(if level <= 2 { 6. } else { 2. }))
                            .text_size(px(sz))
                            .line_height(px(lh))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens::ink())
                            .when(level <= 2, |d| d.pb(px(4.)).border_b_1().border_color(tokens::hairline()))
                            .child(strip_inline_md(&text)),
                    );
                }
                MdBlock::Code(code) => {
                    container = container.child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(6.))
                            .bg(tokens::alpha(tokens::ink(), 0.05))
                            .border_1()
                            .border_color(tokens::hairline())
                            .font_family(MONO)
                            .text_size(px(11.5))
                            .line_height(px(17.))
                            .text_color(tokens::ink())
                            .overflow_x_hidden()
                            .child(code),
                    );
                }
                MdBlock::Quote(text) => {
                    container = container.child(
                        div()
                            .pl(px(12.))
                            .border_l_2()
                            .border_color(tokens::accent())
                            .text_color(tokens::ink_dim())
                            .child(strip_inline_md(&text)),
                    );
                }
                MdBlock::ListItem(marker, text) => {
                    container = container.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.))
                            .pl(px(6.))
                            .child(div().flex_none().text_color(tokens::ink_faint()).child(marker))
                            .child(div().flex_1().min_w_0().child(strip_inline_md(&text))),
                    );
                }
                MdBlock::Table { headers, alignments, rows } => {
                    let weights = table_column_weights(&headers, &rows);
                    let total_w: f32 = weights.iter().sum::<f32>().max(1.0);
                    let min_table_w = (headers.len() as f32 * 96.0).max(0.0);

                    let render_cell = |col: usize, raw: &str, is_header: bool| {
                        let frac = weights.get(col).copied().unwrap_or(1.0) / total_w;
                        let align = alignments.get(col).copied().unwrap_or(TableAlign::Left);
                        let is_code_cell = !is_header
                            && raw.len() >= 2
                            && raw.starts_with('`')
                            && raw.ends_with('`')
                            && !raw[1..raw.len() - 1].contains('`');
                        let text = strip_inline_md(raw);
                        div()
                            .w(relative(frac))
                            .min_w_0()
                            .px(px(10.))
                            .py(px(if is_header { 7. } else { 6. }))
                            .when(col > 0, |d| d.border_l_1().border_color(tokens::hairline()))
                            .when(align == TableAlign::Left, |d| d.text_left())
                            .when(align == TableAlign::Center, |d| d.text_center())
                            .when(align == TableAlign::Right, |d| d.text_right())
                            .when(is_code_cell, |d| d.font_family(MONO).text_size(px(11.5)))
                            .child(text)
                    };

                    let mut header_row = div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .bg(tokens::alpha(tokens::ink(), 0.06))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(tokens::ink());
                    for (col, h) in headers.iter().enumerate() {
                        header_row = header_row.child(render_cell(col, h, true));
                    }

                    let mut table = div()
                        .w_full()
                        .min_w(px(min_table_w))
                        .flex()
                        .flex_col()
                        .child(header_row);

                    for (ri, row) in rows.iter().enumerate() {
                        let mut tr = div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .border_t_1()
                            .border_color(tokens::hairline())
                            .when(ri % 2 == 1, |d| d.bg(tokens::alpha(tokens::ink(), 0.025)))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(tokens::ink());
                        for col in 0..headers.len() {
                            let cell = row.get(col).map(String::as_str).unwrap_or("");
                            tr = tr.child(render_cell(col, cell, false));
                        }
                        table = table.child(tr);
                    }

                    let id = table_idx;
                    table_idx += 1;
                    container = container.child(
                        div()
                            .id(("md-table", id))
                            .w_full()
                            .overflow_x_scroll()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(tokens::hairline())
                            .child(table),
                    );
                }
                MdBlock::Rule => {
                    container = container.child(div().my(px(4.)).h(px(1.)).bg(tokens::hairline()));
                }
                MdBlock::Paragraph(text) => {
                    container = container.child(div().child(strip_inline_md(&text)));
                }
            }
        }
        container.into_any_element()
    }

    fn render_svg_preview(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let svg_img = Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            self.content.as_bytes().to_vec(),
        ));
        div()
            .id("svg-preview")
            .key_context(PREVIEW_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save_action))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        img(svg_img)
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .px(px(12.))
                    .border_t_1()
                    .border_color(tokens::hairline())
                    .bg(tokens::sidebar_tint())
                    .flex()
                    .items_center()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(format!("SVG Vector  ·  {} bytes", self.content.len())),
            )
            .into_any_element()
    }

    fn render_csv_preview(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let delim = if self.ext == "tsv" { '\t' } else { ',' };
        let rows = parse_delimited_table(&self.content, delim);
        let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
        let total_rows = rows.len();
        let shown = rows.len().min(500);

        let mut table = div()
            .flex()
            .flex_col()
            .min_w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(tokens::hairline());

        for (r_idx, row) in rows.iter().take(shown).enumerate() {
            let is_header = r_idx == 0;
            let mut tr = div()
                .flex()
                .flex_row()
                .when(is_header, |d| {
                    d.bg(tokens::alpha(tokens::ink(), 0.06))
                        .font_weight(FontWeight::SEMIBOLD)
                        .border_b_1()
                        .border_color(tokens::separator())
                })
                .when(!is_header && r_idx % 2 == 0, |d| {
                    d.bg(tokens::alpha(tokens::ink(), 0.025))
                })
                .when(!is_header && r_idx + 1 < shown, |d| {
                    d.border_b_1().border_color(tokens::hairline())
                });
            for c_idx in 0..col_count {
                let text = row.get(c_idx).map(String::as_str).unwrap_or("");
                tr = tr.child(
                    div()
                        .w(px(140.))
                        .flex_none()
                        .px(px(10.))
                        .py(px(5.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .when(c_idx > 0, |d| d.border_l_1().border_color(tokens::hairline()))
                        .font_family(if is_header { SYSTEM } else { MONO })
                        .text_size(px(11.5))
                        .text_color(if is_header { tokens::ink() } else { tokens::ink_dim() })
                        .child(text.to_string()),
                );
            }
            table = table.child(tr);
        }

        div()
            .id("csv-preview")
            .key_context(PREVIEW_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save_action))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(
                div()
                    .id("csv-preview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .p(px(14.))
                    .child(table),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .px(px(12.))
                    .border_t_1()
                    .border_color(tokens::hairline())
                    .bg(tokens::sidebar_tint())
                    .flex()
                    .items_center()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(format!(
                        "{}  ·  {total_rows} rows × {col_count} cols{}",
                        self.ext.to_ascii_uppercase(),
                        if total_rows > shown {
                            format!(" (showing first {shown})")
                        } else {
                            String::new()
                        }
                    )),
            )
            .into_any_element()
    }
}

/// RFC-4180 style CSV/TSV parser supporting quoted fields and `""` escapes.
fn parse_delimited_table(input: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delim {
            row.push(std::mem::take(&mut field));
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if ch != '\r' {
            field.push(ch);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let clean = new_text.replace("\r\n", "\n").replace('\r', "\n");
        self.apply_edit(range, &clean, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let clean = new_text.replace("\r\n", "\n").replace('\r', "\n");
        let start = self.clamp_boundary(range.start);
        let end = self.clamp_boundary(range.end).max(start);
        if self.marked_range.is_none() {
            self.push_undo();
        }
        self.content.replace_range(start..end, &clean);
        self.rebuild_line_index();
        self.marked_range = (!clean.is_empty()).then(|| start..start + clean.len());
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .map(|rel| (start + rel.start).min(self.content.len())..(start + rel.end).min(self.content.len()))
            .unwrap_or_else(|| start + clean.len()..start + clean.len());
        self.keep_cursor_visible = true;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let line = self.line_of_offset(range.start);
        let x = PAD_X + self.x_for_offset_on_line(line, range.start) - self.scroll_x;
        let y = PAD_Y + line as f32 * LINE_H - self.scroll_y;
        let origin = bounds.origin + point(px(x.max(0.0)), px(y));
        Some(Bounds::new(origin, size(px(2.0), px(LINE_H))))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

impl Render for CodeEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut outer = div()
            .id("code-editor-host")
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()));

        if self.conflict_on_disk {
            outer = outer.child(self.conflict_banner(cx));
        }
        if let Some(err) = self.save_error.clone() {
            outer = outer.child(self.save_error_banner(&err, cx));
        }
        if self.is_previewing {
            let preview = match self.ext.as_str() {
                "svg" => self.render_svg_preview(cx),
                "csv" | "tsv" => self.render_csv_preview(cx),
                _ => self.render_markdown_preview(cx),
            };
            return outer.child(preview);
        }

        let canvas = div()
            .id("code-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_back))
            .on_action(cx.listener(Self::delete_word_forward))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save_action))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .child(EditorCanvas { editor: cx.entity() });

        outer.child(canvas)
    }
}

// --- Virtualized Canvas Element ---

struct EditorCanvas {
    editor: Entity<CodeEditor>,
}

struct GutterRow {
    origin: Point<Pixels>,
    shaped: ShapedLine,
}

struct EditorPrepaint {
    code_bounds: Bounds<Pixels>,
    gutter_border: PaintQuad,
    active_row_bg: Option<PaintQuad>,
    gutter_rows: Vec<GutterRow>,
    code_rows: Vec<(Point<Pixels>, ShapedLine)>,
    cached_rows: Vec<CachedRow>,
    selections: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    v_thumb: Option<PaintQuad>,
    h_thumb: Option<PaintQuad>,
    gutter_w: f32,
    cell_w: f32,
    scroll_y: f32,
    scroll_x: f32,
}

impl Element for EditorCanvas {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> EditorPrepaint {
        let font = crate::fonts::font(MONO);
        let font_size = px(FONT_SIZE);
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&font);
        let cell_w = text_system
            .advance(font_id, font_size, '0')
            .map(|s| f32::from(s.width))
            .unwrap_or(7.2)
            .max(4.0);

        let e = self.editor.read(cx);
        let total_lines = e.line_count();
        let digits = total_lines.ilog10() as usize + 1;
        let gutter_w = ((digits.max(3) as f32) * cell_w + 22.0).ceil();
        let code_left = bounds.origin.x + px(gutter_w);
        let code_w = (f32::from(bounds.size.width) - gutter_w).max(1.0);
        let code_h = f32::from(bounds.size.height).max(1.0);
        let code_bounds = Bounds::new(point(code_left, bounds.origin.y), size(px(code_w), px(code_h)));

        let cursor_offset = e.cursor_offset();
        let cursor_line = e.line_of_offset(cursor_offset);
        let mut scroll_y = e.scroll_y;
        let mut scroll_x = e.scroll_x;

        if e.keep_cursor_visible {
            let cursor_top = PAD_Y + cursor_line as f32 * LINE_H;
            let cursor_bottom = cursor_top + LINE_H;
            if cursor_top < scroll_y + PAD_Y {
                scroll_y = (cursor_top - PAD_Y).max(0.0);
            } else if cursor_bottom > scroll_y + code_h - PAD_Y {
                scroll_y = (cursor_bottom - code_h + PAD_Y).max(0.0);
            }
            let approx_cursor_x = PAD_X + e.col_of_offset(cursor_offset) as f32 * cell_w;
            if approx_cursor_x < scroll_x + PAD_X {
                scroll_x = (approx_cursor_x - PAD_X).max(0.0);
            } else if approx_cursor_x > scroll_x + code_w - PAD_X * 3.0 {
                scroll_x = (approx_cursor_x - code_w + PAD_X * 3.0).max(0.0);
            }
        }
        let max_sy = e.max_scroll_y(code_h);
        let max_sx = ((e.max_line_cols + 6) as f32 * cell_w + PAD_X * 2.0 - code_w).max(0.0);
        scroll_y = scroll_y.clamp(0.0, max_sy);
        scroll_x = scroll_x.clamp(0.0, max_sx);

        let first_line = ((scroll_y - PAD_Y).max(0.0) / LINE_H).floor() as usize;
        let last_line = (((scroll_y + code_h) / LINE_H).ceil() as usize + 1).min(total_lines);

        let sel = e.selected_range.clone();
        let marked = e.marked_range.clone();
        let ext = e.ext.clone();

        let mut gutter_rows = Vec::with_capacity(last_line.saturating_sub(first_line));
        let mut code_rows = Vec::with_capacity(last_line.saturating_sub(first_line));
        let mut cached_rows = Vec::with_capacity(last_line.saturating_sub(first_line));
        let mut selections = Vec::new();
        let mut cursor_quad = None;
        let mut active_row_bg = None;

        for line_idx in first_line..last_line {
            let row_y = bounds.origin.y + px(PAD_Y + line_idx as f32 * LINE_H - scroll_y);
            if line_idx == cursor_line {
                active_row_bg = Some(fill(
                    Bounds::new(point(bounds.origin.x, row_y), size(bounds.size.width, px(LINE_H))),
                    tokens::alpha(tokens::ink(), 0.045),
                ));
            }

            let num_str = (line_idx + 1).to_string();
            let num_color = Hsla::from(if line_idx == cursor_line {
                tokens::ink()
            } else {
                tokens::ink_faint()
            });
            let num_run = [TextRun {
                len: num_str.len(),
                font: font.clone(),
                color: num_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped_num = text_system.shape_line(SharedString::from(num_str), font_size, &num_run, None);
            let num_x = bounds.origin.x + px((gutter_w - 10.0 - f32::from(shaped_num.width)).max(4.0));
            gutter_rows.push(GutterRow {
                origin: point(num_x, row_y),
                shaped: shaped_num,
            });

            let range = e.line_range(line_idx);
            let raw_line = &e.content[range.clone()];
            let expanded = expand_line_tabs(raw_line);
            let marked_on_line = marked.as_ref().and_then(|m| {
                let a = m.start.max(range.start);
                let b = m.end.min(range.end);
                (a < b).then(|| {
                    let da = expanded.raw_to_disp[a - range.start];
                    let db = expanded.raw_to_disp[b - range.start];
                    da..db
                })
            });
            let runs = highlight_line(&expanded.display, &ext, &font, marked_on_line);
            let shaped = text_system.shape_line(
                SharedString::from(expanded.display.clone()),
                font_size,
                &runs,
                None,
            );

            let line_code_x = code_left + px(PAD_X - scroll_x);
            if !sel.is_empty() && sel.start <= range.end && sel.end >= range.start {
                let raw_a = sel.start.clamp(range.start, range.end) - range.start;
                let raw_b = sel.end.clamp(range.start, range.end) - range.start;
                let disp_a = expanded.raw_to_disp[raw_a];
                let disp_b = expanded.raw_to_disp[raw_b];
                let x_a = line_code_x + shaped.x_for_index(disp_a);
                let mut x_b = line_code_x + shaped.x_for_index(disp_b);
                if sel.end > range.end {
                    x_b += px(cell_w * 0.75);
                }
                if x_b > x_a {
                    selections.push(fill(
                        Bounds::from_corners(point(x_a, row_y), point(x_b, row_y + px(LINE_H))),
                        tokens::alpha(tokens::accent(), 0.28),
                    ));
                }
            }

            if sel.is_empty() && line_idx == cursor_line {
                let local = cursor_offset.clamp(range.start, range.end) - range.start;
                let disp = expanded.raw_to_disp[local];
                let cx_px = line_code_x + shaped.x_for_index(disp);
                cursor_quad = Some(fill(
                    Bounds::new(point(cx_px, row_y), size(px(1.5), px(LINE_H))),
                    tokens::accent(),
                ));
            }

            code_rows.push((point(line_code_x, row_y), shaped.clone()));
            cached_rows.push(CachedRow {
                line_idx,
                expanded,
                shaped,
            });
        }

        let gutter_border = fill(
            Bounds::new(point(code_left - px(1.0), bounds.origin.y), size(px(1.0), bounds.size.height)),
            tokens::hairline(),
        );

        let v_thumb = if max_sy > 1.0 {
            let content_h = total_lines as f32 * LINE_H + PAD_Y * 2.0;
            let track = (code_h - 8.0).max(16.0);
            let thumb_h = (track * (code_h / content_h)).clamp(24.0, track);
            let top = (track - thumb_h) * (scroll_y / max_sy);
            Some(
                fill(
                    Bounds::new(
                        point(bounds.right() - px(7.0), bounds.top() + px(4.0 + top)),
                        size(px(4.5), px(thumb_h)),
                    ),
                    tokens::alpha(tokens::ink_dim(), 0.42),
                )
                .corner_radii(px(2.25)),
            )
        } else {
            None
        };

        let h_thumb = if max_sx > 1.0 {
            let content_w = code_w + max_sx;
            let track = (code_w - 14.0).max(16.0);
            let thumb_w = (track * (code_w / content_w)).clamp(24.0, track);
            let left = (track - thumb_w) * (scroll_x / max_sx);
            Some(
                fill(
                    Bounds::new(
                        point(code_left + px(4.0 + left), bounds.bottom() - px(7.0)),
                        size(px(thumb_w), px(4.5)),
                    ),
                    tokens::alpha(tokens::ink_dim(), 0.42),
                )
                .corner_radii(px(2.25)),
            )
        } else {
            None
        };

        EditorPrepaint {
            code_bounds,
            gutter_border,
            active_row_bg,
            gutter_rows,
            code_rows,
            cached_rows,
            selections,
            cursor: cursor_quad,
            v_thumb,
            h_thumb,
            gutter_w,
            cell_w,
            scroll_y,
            scroll_x,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        prepaint: &mut EditorPrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        let focused = focus_handle.is_focused(window);
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(prepaint.code_bounds, self.editor.clone()),
            cx,
        );

        if let Some(bg) = prepaint.active_row_bg.take() {
            window.paint_quad(bg);
        }
        for row in &prepaint.gutter_rows {
            let _ = row.shaped.paint(row.origin, px(LINE_H), TextAlign::Left, None, window, cx);
        }
        window.paint_quad(prepaint.gutter_border.clone());

        let selections = std::mem::take(&mut prepaint.selections);
        let cursor = prepaint.cursor.take();
        let code_bounds = prepaint.code_bounds;
        window.with_content_mask(Some(ContentMask { bounds: code_bounds }), |window| {
            for quad in selections {
                window.paint_quad(quad);
            }
            for (origin, line) in &prepaint.code_rows {
                let _ = line.paint(*origin, px(LINE_H), TextAlign::Left, None, window, cx);
            }
            if focused {
                if let Some(c) = cursor {
                    window.paint_quad(c);
                }
            }
        });

        if let Some(v) = prepaint.v_thumb.take() {
            window.paint_quad(v);
        }
        if let Some(h) = prepaint.h_thumb.take() {
            window.paint_quad(h);
        }

        let cached = std::mem::take(&mut prepaint.cached_rows);
        let (gw, cw, sy, sx) = (
            prepaint.gutter_w,
            prepaint.cell_w,
            prepaint.scroll_y,
            prepaint.scroll_x,
        );
        self.editor.update(cx, |e, _| {
            e.last_bounds = Some(bounds);
            e.last_code_bounds = Some(code_bounds);
            e.last_gutter_w = gw;
            e.last_cell_w = cw;
            e.scroll_y = sy;
            e.scroll_x = sx;
            e.keep_cursor_visible = false;
            e.last_rows = cached;
        });
    }
}

// --- Lightweight Per-Line Syntax Highlighting ---

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn keywords_for_ext(ext: &str) -> &'static [&'static str] {
    match ext {
        "rs" => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        "swift" => &[
            "actor", "as", "async", "await", "break", "case", "catch", "class", "continue",
            "default", "defer", "do", "else", "enum", "extension", "false", "fileprivate",
            "final", "for", "func", "guard", "if", "import", "in", "init", "internal", "is",
            "lazy", "let", "nil", "open", "override", "private", "protocol", "public", "return",
            "self", "Self", "static", "struct", "super", "switch", "throw", "throws", "true",
            "try", "typealias", "var", "weak", "where", "while",
        ],
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => &[
            "async", "await", "break", "case", "catch", "class", "const", "continue", "default",
            "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for",
            "from", "function", "if", "implements", "import", "in", "instanceof", "interface",
            "let", "new", "null", "of", "private", "protected", "public", "readonly", "return",
            "static", "super", "switch", "this", "throw", "true", "try", "type", "typeof",
            "undefined", "var", "void", "while", "yield",
        ],
        "py" => &[
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
            "continue", "def", "del", "elif", "else", "except", "finally", "for", "from",
            "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
            "raise", "return", "try", "while", "with", "yield",
        ],
        "go" => &[
            "break", "case", "chan", "const", "continue", "default", "defer", "else",
            "fallthrough", "for", "func", "go", "goto", "if", "import", "interface", "map",
            "package", "range", "return", "select", "struct", "switch", "type", "var", "true",
            "false", "nil",
        ],
        "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" => &[
            "auto", "bool", "break", "case", "catch", "char", "class", "const", "constexpr",
            "continue", "default", "delete", "do", "double", "else", "enum", "explicit", "extern",
            "false", "float", "for", "if", "inline", "int", "long", "namespace", "new", "nullptr",
            "override", "private", "protected", "public", "return", "short", "signed", "sizeof",
            "static", "struct", "switch", "template", "this", "throw", "true", "typedef",
            "typename", "union", "unsigned", "using", "virtual", "void", "volatile", "while",
        ],
        "sh" | "bash" | "zsh" | "ps1" => &[
            "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "case", "esac",
            "while", "until", "function", "return", "local", "export", "param", "foreach",
            "switch", "try", "catch", "finally", "true", "false",
        ],
        "json" | "toml" | "yaml" | "yml" => &["true", "false", "null"],
        _ => &[],
    }
}

fn highlight_line(
    line: &str,
    ext: &str,
    base_font: &gpui::Font,
    marked: Option<Range<usize>>,
) -> Vec<TextRun> {
    if line.is_empty() {
        return vec![TextRun {
            len: 0,
            font: base_font.clone(),
            color: Hsla::from(tokens::ink()),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let c_text = Hsla::from(tokens::ink());
    let c_comment = Hsla::from(tokens::ink_faint());
    let c_keyword = Hsla::from(tokens::accent());
    let c_string = Hsla::from(tokens::diff_add());
    let c_number = Hsla::from(tokens::attention());
    let c_heading = Hsla::from(tokens::accent());

    let mut spans: Vec<(usize, usize, Hsla, FontWeight, FontStyle)> = Vec::new();
    let push_span = |spans: &mut Vec<(usize, usize, Hsla, FontWeight, FontStyle)>,
                     start: usize,
                     end: usize,
                     color: Hsla,
                     weight: FontWeight,
                     style: FontStyle| {
        if start >= end {
            return;
        }
        if let Some(last) = spans.last_mut() {
            if last.1 == start && last.2 == color && last.3 == weight && last.4 == style {
                last.1 = end;
                return;
            }
        }
        spans.push((start, end, color, weight, style));
    };

    if matches!(ext, "md" | "markdown") {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            push_span(&mut spans, 0, line.len(), c_heading, FontWeight::SEMIBOLD, FontStyle::Normal);
        } else if trimmed.starts_with("```") {
            push_span(&mut spans, 0, line.len(), c_comment, FontWeight::NORMAL, FontStyle::Normal);
        } else if trimmed.starts_with('>') {
            push_span(&mut spans, 0, line.len(), c_comment, FontWeight::NORMAL, FontStyle::Italic);
        } else {
            push_span(&mut spans, 0, line.len(), c_text, FontWeight::NORMAL, FontStyle::Normal);
        }
        return apply_marked_underline(spans, base_font, marked);
    }

    let hash_comment = matches!(ext, "py" | "sh" | "bash" | "zsh" | "ps1" | "toml" | "yaml" | "yml");
    let slash_comment = matches!(
        ext,
        "rs" | "swift" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "go" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "jsonc"
    );
    let keywords = keywords_for_ext(ext);
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < line.len() {
        let b = bytes[i];
        if slash_comment && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            push_span(&mut spans, i, line.len(), c_comment, FontWeight::NORMAL, FontStyle::Italic);
            break;
        }
        if hash_comment && b == b'#' {
            push_span(&mut spans, i, line.len(), c_comment, FontWeight::NORMAL, FontStyle::Italic);
            break;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            // In Rust, `'a` can be a lifetime rather than a char literal.
            if ext == "rs" && quote == b'\'' {
                let rest = &line[i + 1..];
                let is_char_lit = rest.starts_with('\\')
                    || rest
                        .chars()
                        .next()
                        .is_some_and(|ch| rest.get(ch.len_utf8()..).is_some_and(|after| after.starts_with('\'')));
                if !is_char_lit {
                    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
                    push_span(&mut spans, i, i + ch_len, c_text, FontWeight::NORMAL, FontStyle::Normal);
                    i += ch_len;
                    continue;
                }
            }
            let start = i;
            i += 1;
            while i < line.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < line.len() {
                        i += line[i..].chars().next().map_or(1, char::len_utf8);
                    }
                    continue;
                }
                let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += ch_len;
            }
            push_span(&mut spans, start, i, c_string, FontWeight::NORMAL, FontStyle::Normal);
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        if ch.is_ascii_digit() && (i == 0 || !is_ident_char(line[..i].chars().next_back().unwrap_or(' '))) {
            let start = i;
            while i < line.len() {
                let c = line[i..].chars().next().unwrap_or(' ');
                if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut spans, start, i, c_number, FontWeight::NORMAL, FontStyle::Normal);
            continue;
        }
        if is_ident_char(ch) {
            let start = i;
            while i < line.len() {
                let c = line[i..].chars().next().unwrap_or(' ');
                if is_ident_char(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let ident = &line[start..i];
            if keywords.contains(&ident) {
                push_span(&mut spans, start, i, c_keyword, FontWeight::MEDIUM, FontStyle::Normal);
            } else {
                push_span(&mut spans, start, i, c_text, FontWeight::NORMAL, FontStyle::Normal);
            }
            continue;
        }
        let step = ch.len_utf8();
        push_span(&mut spans, i, i + step, c_text, FontWeight::NORMAL, FontStyle::Normal);
        i += step;
    }

    apply_marked_underline(spans, base_font, marked)
}

fn apply_marked_underline(
    spans: Vec<(usize, usize, Hsla, FontWeight, FontStyle)>,
    base_font: &gpui::Font,
    marked: Option<Range<usize>>,
) -> Vec<TextRun> {
    let make_run = |len: usize, color: Hsla, weight: FontWeight, style: FontStyle, underlined: bool| TextRun {
        len,
        font: gpui::Font {
            weight,
            style,
            ..base_font.clone()
        },
        color,
        background_color: None,
        underline: underlined.then_some(UnderlineStyle {
            color: Some(color),
            thickness: px(1.0),
            wavy: false,
        }),
        strikethrough: None,
    };

    let Some(m) = marked else {
        return spans
            .into_iter()
            .map(|(a, b, c, w, s)| make_run(b - a, c, w, s, false))
            .collect();
    };

    let mut runs = Vec::with_capacity(spans.len() + 2);
    for (a, b, c, w, s) in spans {
        if b <= m.start || a >= m.end {
            runs.push(make_run(b - a, c, w, s, false));
            continue;
        }
        let u_start = m.start.max(a);
        let u_end = m.end.min(b);
        if a < u_start {
            runs.push(make_run(u_start - a, c, w, s, false));
        }
        if u_start < u_end {
            runs.push(make_run(u_end - u_start, c, w, s, true));
        }
        if u_end < b {
            runs.push(make_run(b - u_end, c, w, s, false));
        }
    }
    runs
}

// --- Minimal Markdown Block Parser for Preview Toggle ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, PartialEq, Eq)]
enum MdBlock {
    Heading(u8, String),
    Code(String),
    Quote(String),
    ListItem(String, String),
    Table {
        headers: Vec<String>,
        alignments: Vec<TableAlign>,
        rows: Vec<Vec<String>>,
    },
    Rule,
    Paragraph(String),
}

fn split_table_cells(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = if inner.ends_with('|') && !inner.ends_with("\\|") {
        &inner[..inner.len() - 1]
    } else {
        inner
    };

    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if !in_code && chars.peek() == Some(&'|') => {
                chars.next();
                cur.push('|');
            }
            '`' => {
                in_code = !in_code;
                cur.push('`');
            }
            '|' if !in_code => {
                cells.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    cells.push(cur.trim().to_string());
    (!cells.is_empty()).then_some(cells)
}

fn parse_table_delimiter(line: &str) -> Option<Vec<TableAlign>> {
    let cells = split_table_cells(line)?;
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let s = cell.trim();
        if s.is_empty() {
            return None;
        }
        let left = s.starts_with(':');
        let right = s.ends_with(':');
        let core = s.trim_start_matches(':').trim_end_matches(':');
        if core.is_empty() || !core.chars().all(|c| c == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        });
    }
    (!aligns.is_empty()).then_some(aligns)
}

fn is_non_table_block_start(trimmed: &str) -> bool {
    if trimmed.is_empty() || trimmed.starts_with("```") {
        return true;
    }
    if (trimmed.starts_with("---") || trimmed.starts_with("***"))
        && trimmed.chars().all(|c| c == '-' || c == '*' || c == ' ')
        && trimmed.matches(['-', '*']).count() >= 3
    {
        return true;
    }
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        return true;
    }
    if trimmed.starts_with("> ") || trimmed == ">" {
        return true;
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return true;
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && trimmed.get(digits..digits + 2) == Some(". ")
}

fn table_column_weights(headers: &[String], rows: &[Vec<String>]) -> Vec<f32> {
    let display_len = |s: &str| -> usize {
        strip_inline_md(s)
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum()
    };
    (0..headers.len())
        .map(|col| {
            let mut max_len = display_len(&headers[col]);
            for row in rows {
                if let Some(cell) = row.get(col) {
                    max_len = max_len.max(display_len(cell));
                }
            }
            (max_len as f32).clamp(6.0, 36.0)
        })
        .collect()
}

fn parse_markdown_blocks(src: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut lines = src.lines().peekable();
    let mut para = String::new();
    let flush_para = |para: &mut String, blocks: &mut Vec<MdBlock>| {
        if !para.is_empty() {
            blocks.push(MdBlock::Paragraph(std::mem::take(para)));
        }
    };

    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            flush_para(&mut para, &mut blocks);
            let mut code = String::new();
            for inner in lines.by_ref() {
                if inner.trim_start().starts_with("```") {
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(inner);
            }
            blocks.push(MdBlock::Code(code));
            continue;
        }
        if trimmed.is_empty() {
            flush_para(&mut para, &mut blocks);
            continue;
        }
        if (trimmed.starts_with("---") || trimmed.starts_with("***"))
            && trimmed.chars().all(|c| c == '-' || c == '*' || c == ' ')
            && trimmed.matches(['-', '*']).count() >= 3
        {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Rule);
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Heading(hashes as u8, trimmed[hashes + 1..].trim().to_string()));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ").or_else(|| (trimmed == ">").then_some("")) {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::Quote(rest.to_string()));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::ListItem("•".into(), rest.to_string()));
            continue;
        }
        let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && trimmed.get(digits..digits + 2) == Some(". ") {
            flush_para(&mut para, &mut blocks);
            blocks.push(MdBlock::ListItem(
                format!("{}.", &trimmed[..digits]),
                trimmed[digits + 2..].to_string(),
            ));
            continue;
        }
        if let Some(headers) = split_table_cells(trimmed) {
            if let Some(aligns) = lines.peek().and_then(|next| parse_table_delimiter(next)) {
                if aligns.len() == headers.len() {
                    flush_para(&mut para, &mut blocks);
                    lines.next(); // consume delimiter row
                    let col_count = headers.len();
                    let mut rows = Vec::new();
                    while let Some(&next_line) = lines.peek() {
                        let next_trimmed = next_line.trim_start();
                        if is_non_table_block_start(next_trimmed) {
                            break;
                        }
                        let Some(mut cells) = split_table_cells(next_trimmed) else {
                            break;
                        };
                        lines.next();
                        cells.resize(col_count, String::new());
                        rows.push(cells);
                    }
                    blocks.push(MdBlock::Table { headers, alignments: aligns, rows });
                    continue;
                }
            }
        }
        if !para.is_empty() {
            para.push(' ');
        }
        para.push_str(trimmed);
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

fn strip_inline_md(s: &str) -> String {
    s.replace("**", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_change_matches_macos_rules() {
        assert_eq!(ExternalChange::decide(None, "a", "a"), ExternalChange::Ignore);
        assert_eq!(ExternalChange::decide(Some("a"), "a", "a"), ExternalChange::Ignore);
        assert_eq!(ExternalChange::decide(Some("b"), "a", "a"), ExternalChange::Reload);
        assert_eq!(ExternalChange::decide(Some("b"), "b", "a"), ExternalChange::Adopt);
        assert_eq!(ExternalChange::decide(Some("c"), "b", "a"), ExternalChange::Conflict);
    }

    #[test]
    fn tab_expansion_maps_offsets_bidirectionally() {
        let e = expand_line_tabs("a\t中b");
        // "a" at col 0 -> "\t" expands to 3 spaces -> "中" (3 UTF-8 bytes) -> "b"
        assert_eq!(e.display, "a   中b");
        assert_eq!(e.raw_to_disp[0], 0);
        assert_eq!(e.raw_to_disp[1], 1);
        assert_eq!(e.raw_to_disp[2], 4); // start of '中'
        assert_eq!(e.raw_to_disp[5], 7); // start of 'b'
        assert_eq!(e.disp_to_raw[0], 0);
        assert_eq!(e.disp_to_raw[1], 1);
        assert_eq!(e.disp_to_raw[3], 1); // inside expanded tab maps to '\t'
        assert_eq!(e.disp_to_raw[4], 2); // '中'
        assert_eq!(e.disp_to_raw[7], 5); // 'b'
    }

    #[test]
    fn line_index_handles_empty_trailing_and_cjk_lines() {
        let (starts, max_cols) = compute_line_index("fn a() {\n    你好\n}\n");
        assert_eq!(starts, vec![0, 9, 20, 22]);
        assert_eq!(max_cols, 8);
    }

    #[test]
    fn highlighter_keeps_valid_utf8_run_lengths() {
        let font = gpui::font(MONO);
        let line = "let greeting = \"你好，世界\"; // 注释 123";
        let runs = highlight_line(line, "rs", &font, Some(4..12));
        let total: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total, line.len());
        let mut at = 0usize;
        for r in &runs {
            at += r.len;
            assert!(line.is_char_boundary(at), "run ended off UTF-8 char boundary at {at}");
        }
    }

    #[test]
    fn markdown_parser_extracts_headings_lists_and_code() {
        let blocks = parse_markdown_blocks("# Title\n\n- one\n- two\n\n```rs\nlet x = 1;\n```\n");
        assert_eq!(
            blocks,
            vec![
                MdBlock::Heading(1, "Title".into()),
                MdBlock::ListItem("•".into(), "one".into()),
                MdBlock::ListItem("•".into(), "two".into()),
                MdBlock::Code("let x = 1;".into()),
            ]
        );
    }

    #[test]
    fn markdown_parser_extracts_gfm_tables_with_alignment_and_escaped_pipes() {
        let md = "\
| Token | Value | Use |
| :--- | :---: | ---: |
| `--bg` | `#fbfaf7` | App \\| chat `a | b` |
| `--ink` | `#1a1a14` |
Next paragraph
";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(
            blocks,
            vec![
                MdBlock::Table {
                    headers: vec!["Token".into(), "Value".into(), "Use".into()],
                    alignments: vec![TableAlign::Left, TableAlign::Center, TableAlign::Right],
                    rows: vec![
                        vec!["`--bg`".into(), "`#fbfaf7`".into(), "App | chat `a | b`".into()],
                        vec!["`--ink`".into(), "`#1a1a14`".into(), String::new()],
                    ],
                },
                MdBlock::Paragraph("Next paragraph".into()),
            ]
        );
    }
}
