//! The Browser column, right of the terminal, as the macOS app's: Fleet |
//! Terminal | Browser, shown or hidden per worktree by the toggle at the
//! window's top-right corner or ⇧⌘B (alt+shift+b elsewhere: ctrl+shift+b is
//! the sidebar's there). Files opened from the left column, or from a pane's
//! Preview, open in the worktree's Browser as editable tabs, drawn in the
//! column's header: a new tab right of the one on screen, an open item reused
//! (preserving unsaved edits while checking disk changes). Opening shows the
//! Browser for that worktree and hands it the keyboard; closing the last open
//! tab automatically hides that worktree's Browser and hands keyboard focus
//! back to the terminal pane (as macOS `BrowserPaneView.onLastTabClosed`).
//! Switching to another worktree shows that worktree's own Browser state (open
//! or closed). Opening the Browser manually via the header toggle when empty
//! shows the recently opened items page.
//!
//! Room comes as on macOS (`BrowserFit`): Terminal gives way down to
//! `MIN_TERMINAL`, then Browser down to `MIN_BROWSER`; Fleet never does.
//! Compact lays no column out: the toggle opens the Browser as a drawer over
//! the terminal instead. While the column is on screen the terminal shows
//! the worktree's panes as tabs (the compact presentation) and zoom is
//! refused; the split tree itself never changes.
//!
//! The column can also fill the window (the button left of the toggle, or
//! the zoom key with the keyboard in the Browser): the terminal is hidden —
//! its sessions run on — and the fleet keeps its own toggle. Hiding the
//! Browser or going compact ends it, and it is not kept across launches.
//!
//! `browser_width` is kept in config.json; each worktree's tabs and
//! `visible` state are kept in `browser_store`.

use gpui::{
    div, prelude::*, px, svg, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, SharedString, Window,
};

use super::{caption_buttons, chrome_icon, drag_area, glyph, Workspace, HEADER_H};
use crate::assets::icon;
use crate::browser_store::{self, Record, State};
use crate::code_editor::CodeEditor;
use crate::file_preview::{self, FilePreview, LoadedPreview};
use crate::side_panel::OpenItem;
use crate::theme;
use crate::tokens::{self, SYSTEM};
use crate::user_config;
use crate::worktree_git::{self as wg, LoadedFile};

/// The terminal never gives up more than this to the Browser.
pub const MIN_TERMINAL: f32 = 480.0;
pub const DEFAULT_BROWSER: f32 = 520.0;
pub const MIN_BROWSER: f32 = 360.0;
/// Embedded action bar height (`CenterOverlayView.toolbar` on macOS).
const TOOLBAR_H: f32 = 32.0;
/// Recently opened items kept per worktree.
const RECENT_MAX: usize = 10;
/// The start page's column, the macOS one's width.
const EMPTY_COLUMN_W: f32 = 320.0;

/// The column's width for a preferred one: Terminal gives way to
/// `MIN_TERMINAL` first, then Browser to `MIN_BROWSER`.
pub fn column_width(preferred: f32, window: f32, fleet: f32) -> f32 {
    let room = window - fleet - MIN_TERMINAL;
    preferred.max(MIN_BROWSER).min(room).max(MIN_BROWSER)
}

/// A drag of the column's divider, held to what the window has room for.
pub fn dragged_width(width: f32, window: f32, fleet: f32) -> f32 {
    width.min(window - fleet - MIN_TERMINAL).max(MIN_BROWSER)
}

/// The compact drawer's width.
pub fn drawer_width(preferred: f32, window: f32) -> f32 {
    preferred.max(MIN_BROWSER).min(window * 0.85)
}

enum TabContent {
    Unloaded,
    Loading,
    Note(String),
    Editor(Entity<CodeEditor>),
    Preview(Entity<FilePreview>),
}

impl TabContent {
    fn is_unloaded(&self) -> bool {
        matches!(self, Self::Unloaded)
    }
}

pub struct BrowserTab {
    record: Record,
    content: TabContent,
}

impl BrowserTab {
    fn new(record: Record) -> Self {
        Self {
            record,
            content: TabContent::Unloaded,
        }
    }

    fn title(&self) -> String {
        title_of(&self.record)
    }

    /// The second line / toolbar label: the relative path.
    fn detail(&self) -> String {
        self.record.path.clone()
    }

    fn editor(&self) -> Option<&Entity<CodeEditor>> {
        match &self.content {
            TabContent::Editor(e) => Some(e),
            _ => None,
        }
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.editor().is_some_and(|e| e.read(cx).is_dirty())
    }
}

fn title_of(r: &Record) -> String {
    r.path.rsplit('/').next().unwrap_or(&r.path).to_string()
}

/// One worktree's Browser: its tabs, and the keyboard's place in it.
pub struct BrowserPane {
    inner: Tabs,
    pub(super) focus: FocusHandle,
}

impl std::ops::Deref for BrowserPane {
    type Target = Tabs;
    fn deref(&self) -> &Tabs {
        &self.inner
    }
}

impl std::ops::DerefMut for BrowserPane {
    fn deref_mut(&mut self) -> &mut Tabs {
        &mut self.inner
    }
}

#[derive(Default)]
pub struct Tabs {
    tabs: Vec<BrowserTab>,
    /// The tab on screen.
    active: usize,
    recent: Vec<Record>,
    /// Whether this worktree's Browser column is currently shown.
    visible: bool,
}

impl Tabs {
    fn restored(state: Option<&State>) -> Self {
        let state = state.cloned().unwrap_or_default();
        let tabs: Vec<BrowserTab> = state.tabs.into_iter().map(BrowserTab::new).collect();
        let active = state.active.unwrap_or(0).min(tabs.len().saturating_sub(1));
        Self {
            tabs,
            active,
            recent: state.recent,
            visible: state.visible,
        }
    }

    fn state(&self) -> State {
        State {
            tabs: self.tabs.iter().map(|t| t.record.clone()).collect(),
            active: (!self.tabs.is_empty()).then_some(self.active),
            recent: self.recent.clone(),
            visible: self.visible,
        }
    }

    fn remember(&mut self, record: &Record) {
        let key = record.key();
        self.recent.retain(|r| r.key() != key);
        self.recent.insert(0, record.clone());
        self.recent.truncate(RECENT_MAX);
    }

    /// Close tab `at`; the one on screen stays on screen, closing it shows
    /// its left neighbour. Returns `true` when closing this tab emptied the
    /// Browser (`onLastTabClosed` on macOS).
    fn close(&mut self, at: usize) -> bool {
        if at >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(at);
        if self.active > at || (self.active == at && at > 0) {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        self.tabs.is_empty()
    }
}

impl Workspace {
    /// Whether `worktree`'s Browser column is open (either already loaded in
    /// memory or persisted on disk).
    fn browser_visible_for(&self, worktree: &str) -> bool {
        if let Some(pane) = self.browsers.get(worktree) {
            pane.visible
        } else {
            self.browser_saved.get(worktree).is_some_and(|s| s.visible)
        }
    }

    fn current_browser_visible(&self) -> bool {
        self.browser_worktree()
            .as_deref()
            .is_some_and(|wt| self.browser_visible_for(wt))
    }

    /// The Browser as a column beside the terminal (wide windows), scoped to
    /// the currently selected worktree.
    pub(super) fn browser_docked(&self) -> bool {
        !self.compact_active && self.current_browser_visible()
    }

    /// The compact drawer over the terminal.
    pub(super) fn browser_drawer(&self) -> bool {
        self.browser_drawer_open && self.compact_active
    }

    /// The column fills the window in the terminal's place.
    pub(super) fn browser_fills(&self) -> bool {
        self.browser_docked() && self.browser_maximized && !self.settings_open
    }

    /// Fill the window with the Browser, or give the terminal its room back.
    /// Filling hands the Browser the keyboard: the terminal is out of sight.
    pub(super) fn toggle_browser_maximized(&mut self, cx: &mut Context<Self>) {
        if !self.browser_docked() {
            return;
        }
        self.browser_maximized = !self.browser_maximized;
        if self.browser_maximized {
            self.browser_wants_focus = true;
        }
        crate::notify::log("browser.maximize", serde_json::json!({"on": self.browser_maximized}));
        cx.notify();
    }

    /// The zoom key with the keyboard in the docked Browser fills the window
    /// with it (zoom itself is off beside the Browser). False elsewhere.
    pub(super) fn zoom_browser(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let in_browser = self
            .browser_worktree()
            .and_then(|wt| self.browsers.get(&wt))
            .is_some_and(|p| p.focus.contains_focused(window, cx));
        if !self.browser_docked() || !in_browser {
            return false;
        }
        self.toggle_browser_maximized(cx);
        true
    }

    pub(super) fn browser_on_screen(&self) -> bool {
        self.browser_docked() || self.browser_drawer()
    }

    pub(super) fn browser_has_open_tabs(&self, worktree: &str) -> bool {
        if let Some(pane) = self.browsers.get(worktree) {
            !pane.tabs.is_empty()
        } else {
            self.browser_saved.get(worktree).is_some_and(|s| !s.tabs.is_empty())
        }
    }

    /// The column's laid-out width in a window this wide.
    pub(super) fn browser_column_width(&self, window: f32) -> f32 {
        let fleet = if self.sidebar_docked() { self.sidebar_width } else { 0.0 };
        column_width(self.browser_width, window, fleet)
    }

    /// The active worktree's path, whose Browser the column shows (or First
    /// Mate's workspace dir while the full-window First Mate chat is open).
    fn browser_worktree(&self) -> Option<String> {
        self.active_context_worktree()
    }

    /// A worktree's Browser, put back from disk the first time it is asked for.
    fn browser_pane(&mut self, worktree: &str, cx: &mut Context<Self>) -> &mut BrowserPane {
        if !self.browsers.contains_key(worktree) {
            let pane = BrowserPane {
                inner: Tabs::restored(self.browser_saved.get(worktree)),
                focus: cx.focus_handle(),
            };
            self.browsers.insert(worktree.to_string(), pane);
        }
        self.browsers.get_mut(worktree).expect("just inserted")
    }

    /// Keep every worktree's Browser on disk: the ones built this run as
    /// they are, the rest as they were read.
    fn save_browsers(&mut self) {
        for (wt, pane) in &self.browsers {
            let state = pane.state();
            if state.is_empty() {
                self.browser_saved.remove(wt);
            } else {
                self.browser_saved.insert(wt.clone(), state);
            }
        }
        browser_store::save(&self.browser_saved);
    }

    /// Open `item` in its worktree's Browser, show the Browser and hand it the
    /// keyboard.
    pub(super) fn open_in_browser(&mut self, item: OpenItem, cx: &mut Context<Self>) {
        let OpenItem::File { worktree, path } = item;
        self.open_record(Record::file(&worktree, &path), cx);
    }

    fn open_record(&mut self, record: Record, cx: &mut Context<Self>) {
        let worktree = record.worktree.clone();
        let key = record.key();
        let mut existing_editor = None;
        let pane = self.browser_pane(&worktree, cx);
        let at = match pane.tabs.iter().position(|t| t.record.key() == key) {
            Some(i) => {
                if let Some(ed) = pane.tabs[i].editor().cloned() {
                    existing_editor = Some(ed);
                } else {
                    pane.tabs[i].content = TabContent::Unloaded;
                }
                i
            }
            None => {
                let at = if pane.tabs.is_empty() { 0 } else { pane.active + 1 };
                pane.tabs.insert(at, BrowserTab::new(record.clone()));
                at
            }
        };
        pane.active = at;
        pane.remember(&record);
        if let Some(ed) = existing_editor {
            ed.update(cx, |e, cx| e.check_disk_now(cx));
        }
        crate::notify::log("browser.open", serde_json::json!({"tab": key}));
        self.load_browser_tab(&worktree, cx);
        self.show_browser_for(&worktree, cx);
        self.browser_wants_focus = true;
        self.save_browsers();
        cx.notify();
    }

    /// Read the worktree's tab on screen when it has nothing to show yet.
    fn load_browser_tab(&mut self, worktree: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.browsers.get_mut(worktree) else {
            return;
        };
        let active = pane.active;
        let Some(tab) = pane.tabs.get_mut(active) else {
            return;
        };
        if !tab.content.is_unloaded() {
            return;
        }
        tab.content = TabContent::Loading;
        let record = tab.record.clone();
        let key = record.key();
        let worktree = worktree.to_string();
        let rel_path = record.path.clone();
        cx.spawn(async move |this, cx| {
            let load_wt = record.worktree;
            let load_rel = record.path;
            enum LoadResult {
                Editable(wg::LoadedText),
                Preview(std::path::PathBuf, LoadedPreview),
                Note(String),
            }
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let full = wg::join_rel(&load_wt, &load_rel);
                    if file_preview::prefers_preview(&full) {
                        return LoadResult::Preview(full.clone(), file_preview::load_preview(&full));
                    }
                    match wg::load_file(&load_wt, &load_rel) {
                        LoadedFile::Editable(text) => LoadResult::Editable(text),
                        LoadedFile::Note(note) => {
                            if full.is_file() {
                                LoadResult::Preview(full.clone(), file_preview::load_preview(&full))
                            } else {
                                LoadResult::Note(note)
                            }
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |w, cx| {
                let next_content = match loaded {
                    LoadResult::Editable(text) => {
                        let wt = worktree.clone();
                        let rel = rel_path.clone();
                        TabContent::Editor(cx.new(|cx| CodeEditor::new(wt, rel, text, cx)))
                    }
                    LoadResult::Preview(path, preview) => {
                        TabContent::Preview(cx.new(|cx| FilePreview::new(path, preview, cx)))
                    }
                    LoadResult::Note(note) => TabContent::Note(note),
                };
                let mut focus_loaded_editor = false;
                if let Some(pane) = w.browsers.get_mut(&worktree) {
                    if let Some(idx) = pane.tabs.iter().position(|t| t.record.key() == key) {
                        let is_editable = matches!(next_content, TabContent::Editor(_));
                        pane.tabs[idx].content = next_content;
                        if idx == pane.active && is_editable && w.browser_on_screen() {
                            focus_loaded_editor = true;
                        }
                    }
                }
                if focus_loaded_editor && w.browser_worktree().as_deref() == Some(worktree.as_str()) {
                    w.browser_wants_focus = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_browser_tab(&mut self, worktree: &str, at: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.browsers.get_mut(worktree).filter(|p| at < p.tabs.len()) {
            p.active = at;
            self.load_browser_tab(worktree, cx);
            self.browser_wants_focus = true;
            self.save_browsers();
        }
        cx.notify();
    }

    fn close_browser_tab(&mut self, worktree: &str, at: usize, cx: &mut Context<Self>) {
        let mut became_empty = false;
        if let Some(p) = self.browsers.get_mut(worktree) {
            became_empty = p.close(at);
            if !became_empty {
                self.load_browser_tab(worktree, cx);
                self.browser_wants_focus = true;
            }
        }
        if became_empty {
            self.hide_browser_for(worktree, cx);
        } else {
            self.save_browsers();
        }
        cx.notify();
    }

    fn open_tab_externally(worktree: &str, rel_path: &str, cx: &mut Context<Self>) {
        let path = wg::join_rel(worktree, rel_path);
        // Never run `ShellExecuteW` / `open` synchronously inside a GPUI input
        // handler: on Windows, ShellExecuteW pumps COM/DDE messages on the UI
        // thread, which re-enters GPUI's WndProc while `AppCell` is mutably
        // borrowed (panicking or freezing the window into Not Responding).
        cx.spawn(async move |_, cx| {
            let p = path.clone();
            let opened = cx
                .background_executor()
                .spawn(async move { wg::open_in_default_app(&p) })
                .await;
            if !opened {
                cx.update(|cx| cx.reveal_path(&path));
            }
        })
        .detach();
    }

    /// ⌘W with the keyboard in the Browser (and the Browser on screen) closes
    /// its tab on screen. False when the keyboard is elsewhere.
    pub(super) fn close_focused_browser_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.browser_on_screen() {
            return false;
        }
        let Some(wt) = self.browser_worktree() else {
            return false;
        };
        let Some(pane) = self.browsers.get(&wt) else {
            return false;
        };
        if !pane.focus.contains_focused(window, cx) {
            return false;
        }
        // The keyboard is here: ⌘W is the Browser's, even with no tab left
        // to close — it must never fall through to a terminal pane.
        if !pane.tabs.is_empty() {
            let at = pane.active;
            self.close_browser_tab(&wt, at, cx);
        }
        true
    }

    /// Show `worktree`'s Browser for an item just opened: its column, or in
    /// compact the drawer.
    fn show_browser_for(&mut self, worktree: &str, cx: &mut Context<Self>) {
        if self.compact_active {
            self.browser_drawer_open = true;
        } else {
            self.set_browser_visible_for(worktree, true, cx);
        }
    }

    /// Hide `worktree`'s Browser automatically (e.g. when its last open tab
    /// closes) and return keyboard focus to the active terminal pane.
    fn hide_browser_for(&mut self, worktree: &str, cx: &mut Context<Self>) {
        if self.compact_active {
            self.browser_drawer_open = false;
        } else {
            self.set_browser_visible_for(worktree, false, cx);
        }
        self.browser_wants_focus = false;
        self.needs_focus = true;
        crate::notify::log("browser.auto_hide", serde_json::json!({"worktree": worktree}));
    }

    fn set_browser_visible_for(&mut self, worktree: &str, visible: bool, cx: &mut Context<Self>) {
        let pane = self.browser_pane(worktree, cx);
        pane.visible = visible;
        if !visible && self.browser_worktree().as_deref() == Some(worktree) {
            self.browser_maximized = false;
        }
        self.save_browsers();
        cx.notify();
    }

    /// The toggle and ⇧⌘B: toggles ONLY the selected worktree's Browser column
    /// (or compact drawer). Hiding it with the keyboard in it hands the
    /// keyboard to the focused pane.
    pub(super) fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wt) = self.browser_worktree() else {
            return;
        };
        let had_keyboard = self
            .browsers
            .get(&wt)
            .is_some_and(|p| p.focus.contains_focused(window, cx));
        if self.compact_active {
            self.browser_drawer_open = !self.browser_drawer_open;
        } else {
            let visible = !self.browser_visible_for(&wt);
            self.set_browser_visible_for(&wt, visible, cx);
        }
        if self.browser_on_screen() {
            self.browser_pane(&wt, cx);
            self.load_browser_tab(&wt, cx);
        } else if had_keyboard {
            self.needs_focus = true;
        }
        crate::notify::log("browser.toggle", serde_json::json!({"worktree": wt, "shown": self.browser_on_screen()}));
        cx.notify();
    }

    /// Give the Browser (or its active editor) the keyboard once on screen.
    pub(super) fn focus_browser_if_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.browser_wants_focus || !self.browser_on_screen() {
            return;
        }
        let Some(wt) = self.browser_worktree() else {
            return;
        };
        let pane = self.browser_pane(&wt, cx);
        let editor_focus = pane
            .tabs
            .get(pane.active)
            .and_then(|t| t.editor())
            .map(|e| e.read(cx).focus_handle(cx));
        let focus = editor_focus.unwrap_or_else(|| pane.focus.clone());
        window.focus(&focus, cx);
        self.browser_wants_focus = false;
    }

    /// The divider's drag: the column's left edge follows the pointer.
    pub(super) fn drag_browser_divider(&mut self, x: f32, window: &Window) {
        let viewport = f32::from(window.viewport_size().width);
        let fleet = if self.sidebar_docked() { self.sidebar_width } else { 0.0 };
        self.browser_width = dragged_width(viewport - x, viewport, fleet);
    }

    pub(super) fn end_browser_drag(&mut self) {
        let width = self.browser_width;
        user_config::set_later("browser_width", serde_json::json!(width));
    }

    /// Left of the toggle: fill the window with the Browser, or restore.
    fn browser_maximize_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filled = self.browser_maximized;
        chrome_icon(if filled { "minimize-2" } else { "maximize-2" }, filled)
            .when(crate::platform::MAC, |d| d.mr(px(2.)))
            .id("maximize-browser")
            .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.toggle_browser_maximized(cx)))
    }

    /// The window's top-right toggle.
    pub(super) fn browser_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        chrome_icon("panel-right", self.browser_on_screen())
            .when(crate::platform::MAC, |d| d.mr(px(8.)))
            .id("toggle-browser")
            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_browser(window, cx)))
    }

    /// Embedded 32px action toolbar above an open file tab, aligned with macOS
    /// `CenterOverlayView(embedded: true)`: relative path on the left, and
    /// `[Open in Default App] [Preview/Edit] [Save/Saved] [Close]` on the right.
    fn browser_file_toolbar(
        &self,
        worktree: &str,
        active_idx: usize,
        detail: &str,
        editor: Option<Entity<CodeEditor>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let action_btn = |id: &'static str, icon_name: &'static str, tint: gpui::Rgba, enabled: bool| {
            div()
                .id(id)
                .occlude()
                .size(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(tokens::row_hover())))
                .when(!enabled, |d| d.opacity(0.45))
                .child(glyph(icon_name, 11.5, tint))
        };

        let wt_open = worktree.to_string();
        let rel_open = detail.to_string();
        let open_ext = action_btn("browser-open-external", "external-link", tokens::chrome_icon(), true).on_click(
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                Self::open_tab_externally(&wt_open, &rel_open, cx);
            }),
        );

        let preview_btn = editor.as_ref().and_then(|ed| {
            let state = ed.read(cx);
            if !state.is_previewable() {
                return None;
            }
            let previewing = state.is_previewing();
            let ed_click = ed.clone();
            Some(
                action_btn(
                    "browser-toggle-preview",
                    if previewing { "pencil" } else { "eye" },
                    if previewing { tokens::accent() } else { tokens::chrome_icon() },
                    true,
                )
                .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    ed_click.update(cx, |e, cx| e.toggle_preview(window, cx));
                })),
            )
        });

        let save_btn = editor.as_ref().map(|ed| {
            let dirty = ed.read(cx).is_dirty();
            let ed_click = ed.clone();
            let btn = action_btn(
                "browser-save-file",
                if dirty { "save" } else { "check" },
                if dirty { tokens::accent() } else { tokens::chrome_icon() },
                dirty,
            );
            if dirty {
                btn.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    ed_click.update(cx, |e, cx| e.save(cx));
                }))
            } else {
                btn
            }
        });

        let wt_close = worktree.to_string();
        let close_btn = action_btn("browser-toolbar-close", "x", tokens::chrome_icon(), true).on_click(
            cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                w.close_browser_tab(&wt_close, active_idx, cx);
            }),
        );

        div()
            .id("browser-file-toolbar")
            .h(px(TOOLBAR_H))
            .flex_none()
            .px(px(10.))
            .border_b_1()
            .border_color(tokens::hairline())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(2.))
                    .font_family(SYSTEM)
                    .text_size(px(11.))
                    .text_color(tokens::ink_faint())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(detail.to_string()),
            )
            .child(open_ext)
            .when_some(preview_btn, |d, b| d.child(b))
            .when_some(save_btn, |d, b| d.child(b))
            .child(close_btn)
            .into_any_element()
    }

    /// The column (or drawer): its header with the tabs, then the tab on
    /// screen or, with none, the recently opened items.
    pub(super) fn browser_column(&mut self, width: f32, maximized: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let worktree = self.browser_worktree();
        if let Some(wt) = &worktree {
            self.browser_pane(wt, cx);
            self.load_browser_tab(wt, cx);
        }
        let pane = worktree.as_ref().and_then(|wt| self.browsers.get(wt));

        // `.occlude()` lives on the scroll strip (not each tab child) so it
        // blocks `drag_area()` behind the header without blocking this strip's
        // own `should_handle_scroll()` hit test.
        let mut tabs = div()
            .id("browser-tabs")
            .occlude()
            .h_full()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .overflow_x_scroll()
            .font_family(SYSTEM)
            .text_size(px(12.));
        let mut has_tabs = false;
        if let (Some(wt), Some(pane)) = (&worktree, pane) {
            for (i, t) in pane.tabs.iter().enumerate() {
                has_tabs = true;
                let (w1, w2) = (wt.clone(), wt.clone());
                let active = i == pane.active;
                let dirty = t.is_dirty(cx);
                let close = div()
                    .id(SharedString::from(format!("browser-close-{i}")))
                    .ml(px(6.))
                    .px(px(3.))
                    .rounded(px(3.))
                    .text_color(tokens::ink_faint())
                    .hover(|s| s.bg(tokens::row_hover()).text_color(tokens::ink()))
                    .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        w.close_browser_tab(&w2, i, cx)
                    }))
                    .child("×");
                tabs = tabs.child(
                    div()
                        .id(SharedString::from(format!("browser-tab-{i}")))
                        .h(px(24.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_none()
                        .cursor_pointer()
                        .text_color(if active { tokens::ink() } else { tokens::ink_dim() })
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .when(active, |d| d.bg(tokens::row_hover()))
                        .when(!active, |d| d.hover(|s| s.bg(tokens::row_hover())))
                        .child(t.title())
                        .when(dirty, |d| {
                            d.child(
                                div()
                                    .ml(px(5.))
                                    .size(px(6.))
                                    .rounded(px(3.))
                                    .bg(tokens::accent()),
                            )
                        })
                        .child(close)
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.select_browser_tab(&w1, i, cx))),
                );
            }
        }

        let header = div()
            .h(px(HEADER_H))
            .flex_none()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .border_b_1()
            .border_color(tokens::hairline())
            .child(drag_area())
            // In the terminal's place with no fleet beside it: clear of the
            // traffic lights, as the terminal header keeps.
            .when(crate::platform::MAC && self.browser_fills() && !self.sidebar_docked(), |d| d.pl(px(74.)))
            .when(!has_tabs, |d| {
                d.child(
                    div()
                        .ml(px(14.))
                        .flex_1()
                        .font_family(SYSTEM)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::ink())
                        .child("Browser"),
                )
            })
            .when(has_tabs, |d| d.child(div().ml(px(8.)).mr(px(6.)).h_full().flex_1().min_w_0().child(tabs)))
            .when(self.browser_docked(), |d| d.child(self.browser_maximize_button(cx)))
            .child(self.browser_toggle(cx))
            .when(!crate::platform::MAC && self.browser_docked(), |d| d.child(caption_buttons(maximized)));

        let empty = |text: &str| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .font_family(SYSTEM)
                .text_size(px(12.))
                .text_color(tokens::ink_faint())
                .child(text.to_string())
        };

        let active_idx = pane.map(|p| p.active).unwrap_or(0);
        let tab = pane.and_then(|p| p.tabs.get(p.active));
        let active_editor = tab.and_then(|t| t.editor().cloned());
        let detail = tab.map(|t| t.detail());
        let focus = pane.map(|p| p.focus.clone());
        let focus_editor = active_editor.clone();

        let body = match tab.map(|t| &t.content) {
            None => self.browser_empty_page(worktree.as_deref(), cx),
            Some(TabContent::Unloaded | TabContent::Loading) => empty("Reading…").into_any_element(),
            Some(TabContent::Note(text)) => empty(text).into_any_element(),
            Some(TabContent::Editor(editor)) => editor.clone().into_any_element(),
            Some(TabContent::Preview(preview)) => preview.clone().into_any_element(),
        };

        let toolbar = match (worktree.as_deref(), detail.as_deref()) {
            (Some(wt), Some(det)) => Some(self.browser_file_toolbar(wt, active_idx, det, active_editor, cx)),
            _ => None,
        };

        div()
            .id("browser-column")
            .when_some(focus.clone(), |d, f| d.track_focus(&f))
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .border_l_1()
            .border_color(tokens::hairline())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| {
                    if let Some(ed) = &focus_editor {
                        let fh = ed.read(cx).focus_handle(cx);
                        if !fh.is_focused(window) {
                            window.focus(&fh, cx);
                        }
                    } else if let Some(f) = &focus {
                        window.focus(f, cx);
                    }
                }),
            )
            .child(header)
            .when_some(toolbar, |d, tb| d.child(tb))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .into_any_element()
    }

    /// No tab open: what was opened here lately.
    fn browser_empty_page(&self, worktree: Option<&str>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let recent = worktree
            .and_then(|wt| self.browsers.get(wt))
            .map(|p| p.recent.clone())
            .unwrap_or_default();
        // One column of a fixed width, every row on its left edge, as the
        // macOS start page lays it out.
        let mut column = div()
            .w(px(EMPTY_COLUMN_W))
            .max_w_full()
            .flex()
            .flex_col()
            .child(div().px(px(8.)).text_size(px(13.)).text_color(tokens::ink_dim()).child("Nothing open"));
        if !recent.is_empty() {
            column = column.child(
                div()
                    .mt(px(24.))
                    .mb(px(6.))
                    .px(px(8.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::ink_faint())
                    .child("Recently opened"),
            );
            for (i, r) in recent.into_iter().enumerate() {
                let name = r.path.rsplit('/').next().unwrap_or(&r.path).to_string();
                column = column.child(
                    div()
                        .id(("browser-recent", i))
                        .h(px(26.))
                        .px(px(8.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(tokens::alpha(tokens::ink(), 0.08)))
                        .child(svg().path(icon("file-text")).size(px(14.)).flex_none().text_color(tokens::ink_faint()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(tokens::ink()).child(name))
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.open_record(r.clone(), cx))),
                );
            }
        }
        div()
            .id("browser-empty")
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px(px(16.))
            .font_family(SYSTEM)
            .child(column)
            .into_any_element()
    }

    /// The column's divider: a 16pt strip over its left edge.
    pub(super) fn browser_divider(&self, right_of_window: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.browser_divider_hover || self.dragging_browser;
        div()
            .id("browser-divider")
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(right_of_window - 8.))
            .w(px(16.))
            .cursor_col_resize()
            .flex()
            .justify_center()
            .when(active, |d| d.bg(tokens::alpha(tokens::accent(), 0.10)))
            .on_hover(cx.listener(|w, h: &bool, _, cx| {
                w.browser_divider_hover = *h;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|w, _: &MouseDownEvent, _, cx| {
                    w.dragging_browser = true;
                    cx.notify();
                }),
            )
            .child(div().h_full().w(px(if active { 2. } else { 1. })).bg(if active { tokens::accent() } else { tokens::separator() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_gives_way_before_the_browser() {
        // Room for everything: the preferred width.
        assert_eq!(column_width(520.0, 1600.0, 300.0), 520.0);
        // Terminal down to its minimum first.
        assert_eq!(column_width(520.0, 1200.0, 300.0), 420.0);
        // Then Browser, never below its own.
        assert_eq!(column_width(520.0, 900.0, 300.0), MIN_BROWSER);
        assert_eq!(column_width(100.0, 1600.0, 300.0), MIN_BROWSER);
    }

    #[test]
    fn a_drag_is_held_to_the_room_there_is() {
        assert_eq!(dragged_width(900.0, 1600.0, 300.0), 820.0);
        assert_eq!(dragged_width(200.0, 1600.0, 300.0), MIN_BROWSER);
        assert_eq!(drawer_width(520.0, 600.0), 510.0);
        assert_eq!(drawer_width(100.0, 1000.0), MIN_BROWSER);
    }

    #[test]
    fn a_tab_put_back_from_disk_is_named_like_a_fresh_one() {
        assert_eq!(title_of(&Record::file("/w", "src/a.rs")), "a.rs");
        let tab = BrowserTab::new(Record::file("/w", "src/a.rs"));
        assert_eq!(tab.detail(), "src/a.rs");
    }

    #[test]
    fn closing_a_tab_keeps_the_right_one_on_screen_and_signals_last_closed() {
        let mk = |p: &str| BrowserTab::new(Record::file("/w", p));
        let mut pane = Tabs {
            tabs: vec![mk("a"), mk("b"), mk("c")],
            active: 2,
            recent: vec![],
            visible: true,
        };
        assert!(!pane.close(0));
        assert_eq!(pane.active, 1, "c moved left and stays on screen");
        assert!(!pane.close(1));
        assert_eq!(pane.active, 0, "closing the active one shows its left neighbour");
        assert!(!pane.close(5), "out-of-range close does not claim last tab closed");
        assert_eq!(pane.tabs.len(), 1);
        assert!(pane.close(0), "closing the last remaining tab signals auto-hide");
        assert!(pane.tabs.is_empty());
        assert_eq!(pane.state().active, None);
        assert!(!pane.close(0), "closing when already empty is a no-op");
    }

    #[test]
    fn restoring_holds_the_tab_on_show_to_the_tabs_there_are() {
        let state = State {
            tabs: vec![Record::file("/w", "a"), Record::file("/w", "b")],
            active: Some(9),
            recent: vec![],
            visible: true,
        };
        let tabs = Tabs::restored(Some(&state));
        assert_eq!(tabs.active, 1);
        assert!(tabs.visible, "per-worktree visible state restores from disk");
        assert!(tabs.tabs.iter().all(|t| t.content.is_unloaded()), "nothing is read until shown");
        assert_eq!(tabs.state().tabs, state.tabs);
        assert!(tabs.state().visible);

        // A worktree without saved browser state starts closed.
        let fresh = Tabs::restored(None);
        assert!(!fresh.visible);
    }

    #[test]
    fn recent_is_newest_first_without_repeats() {
        let mut pane = Tabs::default();
        for p in ["a", "b", "a"] {
            pane.remember(&Record::file("/w", p));
        }
        assert_eq!(pane.recent.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        for i in 0..20 {
            pane.remember(&Record::file("/w", &i.to_string()));
        }
        assert_eq!(pane.recent.len(), RECENT_MAX);
    }
}
