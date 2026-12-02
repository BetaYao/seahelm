//! The Browser column, right of the terminal, as the macOS app's: Fleet |
//! Terminal | Browser, shown or hidden window-wide by the toggle at the
//! window's top-right corner or ⇧⌘B (ctrl+alt+b elsewhere: ctrl+shift+b is
//! the sidebar's there). Files and changes opened from the left column, or
//! from a pane's Preview, open in the worktree's Browser as tabs, drawn in
//! the column's header: a new tab right of the one on screen, an open item
//! reused (and read again). Opening shows the Browser and hands it the
//! keyboard; hiding it with the keyboard there hands the keyboard back to
//! the focused pane. The last tab closed leaves a page of recently opened
//! items. No web pages: GPUI has no web view, so links still go to the
//! system browser.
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
//! `browser_visible` / `browser_width` are the macOS app's keys in
//! config.json; each worktree's tabs are kept in `browser_store`.

use gpui::{div, prelude::*, px, svg, ClickEvent, Context, FocusHandle, FontWeight, MouseButton, MouseDownEvent, SharedString, Window};

use super::{caption_buttons, chrome_icon, drag_area, Workspace, HEADER_H};
use crate::assets::icon;
use crate::browser_store::{self, Record, State};
use crate::side_panel::{code_lines, OpenItem};
use crate::theme;
use crate::tokens::{self, SYSTEM};
use crate::user_config;
use crate::worktree_git::{self as wg, LineKind, Preview, Stage};

/// The terminal never gives up more than this to the Browser.
pub const MIN_TERMINAL: f32 = 480.0;
pub const DEFAULT_BROWSER: f32 = 520.0;
pub const MIN_BROWSER: f32 = 360.0;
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

pub struct BrowserTab {
    record: Record,
    /// What the left column or the pane menu handed over; None for a tab
    /// put back from disk, whose change is looked up again when it loads.
    open: Option<OpenItem>,
    preview: Option<Preview>,
}

impl BrowserTab {
    fn title(&self) -> String {
        title_of(&self.record)
    }

    /// The second line: the path, and for a change which side it is on.
    fn detail(&self) -> String {
        let r = &self.record;
        if r.kind != "change" {
            return r.path.clone();
        }
        match &self.open {
            Some(OpenItem::Change { change, changes, .. }) => match (&change.old_path, change.stage) {
                (Some(old), _) => format!("{} · renamed from {old}", change.path),
                (None, Stage::Uncommitted) => format!("{} · uncommitted", change.path),
                (None, Stage::Committed) => {
                    let b = changes.base.as_deref().unwrap_or("the base");
                    format!("{} · not in {}", change.path, b.strip_prefix("origin/").unwrap_or(b))
                }
            },
            _ if r.committed() => format!("{} · committed", r.path),
            _ => format!("{} · uncommitted", r.path),
        }
    }
}

fn title_of(r: &Record) -> String {
    let base = r.path.rsplit('/').next().unwrap_or(&r.path).to_string();
    if r.kind == "change" {
        format!("Δ {base}")
    } else {
        base
    }
}

fn record_of(item: &OpenItem) -> Record {
    match item {
        OpenItem::File { worktree, path } => Record::file(worktree, path),
        OpenItem::Change { worktree, change, .. } => Record::change(worktree, &change.path, change.stage == Stage::Committed),
    }
}

/// Read what a tab shows (off the UI thread).
fn read(record: &Record, open: Option<&OpenItem>) -> Preview {
    match open {
        Some(OpenItem::File { worktree, path }) => wg::preview_file(worktree, path),
        Some(OpenItem::Change { worktree, change, changes }) => wg::preview_change(worktree, change, changes),
        None if record.kind == "change" => {
            let changes = wg::changes(&record.worktree);
            let stage = if record.committed() { Stage::Committed } else { Stage::Uncommitted };
            match changes.files.iter().find(|c| c.path == record.path && c.stage == stage) {
                Some(c) => wg::preview_change(&record.worktree, c, &changes),
                None => Preview::Note("No longer changed here".into()),
            }
        }
        None => wg::preview_file(&record.worktree, &record.path),
    }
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
}

impl Tabs {
    fn restored(state: Option<&State>) -> Self {
        let state = state.cloned().unwrap_or_default();
        let tabs: Vec<BrowserTab> = state.tabs.into_iter().map(|record| BrowserTab { record, open: None, preview: None }).collect();
        let active = state.active.unwrap_or(0).min(tabs.len().saturating_sub(1));
        Self { tabs, active, recent: state.recent }
    }

    fn state(&self) -> State {
        State {
            tabs: self.tabs.iter().map(|t| t.record.clone()).collect(),
            active: (!self.tabs.is_empty()).then_some(self.active),
            recent: self.recent.clone(),
        }
    }

    fn remember(&mut self, record: &Record) {
        let key = record.key();
        self.recent.retain(|r| r.key() != key);
        self.recent.insert(0, record.clone());
        self.recent.truncate(RECENT_MAX);
    }

    /// Close tab `at`; the one on screen stays on screen, closing it shows
    /// its left neighbour.
    fn close(&mut self, at: usize) {
        if at >= self.tabs.len() {
            return;
        }
        self.tabs.remove(at);
        if self.active > at || (self.active == at && at > 0) {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
    }
}

impl Workspace {
    /// The Browser as a column beside the terminal (wide windows).
    pub(super) fn browser_docked(&self) -> bool {
        self.browser_visible && !self.compact_active
    }

    /// The compact drawer over the terminal.
    pub(super) fn browser_drawer(&self) -> bool {
        self.browser_drawer_open && self.compact_active
    }

    /// The column fills the window in the terminal's place.
    pub(super) fn browser_fills(&self) -> bool {
        self.browser_docked() && self.browser_maximized && !self.settings_open && !self.first_mate_open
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
        let in_browser = self.browser_worktree().and_then(|wt| self.browsers.get(&wt)).is_some_and(|p| p.focus.contains_focused(window, cx));
        if !self.browser_docked() || !in_browser {
            return false;
        }
        self.toggle_browser_maximized(cx);
        true
    }

    fn browser_on_screen(&self) -> bool {
        self.browser_docked() || self.browser_drawer()
    }

    /// The column's laid-out width in a window this wide.
    pub(super) fn browser_column_width(&self, window: f32) -> f32 {
        let fleet = if self.sidebar_docked() { self.sidebar_width } else { 0.0 };
        column_width(self.browser_width, window, fleet)
    }

    /// The selected worktree's path, whose Browser the column shows.
    fn browser_worktree(&self) -> Option<String> {
        self.selected.as_deref().and_then(|id| self.fleet.find(id)).map(|i| i.worktree_path.clone())
    }

    /// A worktree's Browser, put back from disk the first time it is asked for.
    fn browser_pane(&mut self, worktree: &str, cx: &mut Context<Self>) -> &mut BrowserPane {
        if !self.browsers.contains_key(worktree) {
            let pane = BrowserPane { inner: Tabs::restored(self.browser_saved.get(worktree)), focus: cx.focus_handle() };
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
        let record = record_of(&item);
        self.open_record(record, Some(item), cx);
    }

    fn open_record(&mut self, record: Record, open: Option<OpenItem>, cx: &mut Context<Self>) {
        let worktree = record.worktree.clone();
        let key = record.key();
        let pane = self.browser_pane(&worktree, cx);
        let at = match pane.tabs.iter().position(|t| t.record.key() == key) {
            Some(i) => {
                pane.tabs[i].open = open;
                pane.tabs[i].preview = None;
                i
            }
            None => {
                let at = if pane.tabs.is_empty() { 0 } else { pane.active + 1 };
                pane.tabs.insert(at, BrowserTab { record: record.clone(), open, preview: None });
                at
            }
        };
        pane.active = at;
        pane.remember(&record);
        crate::notify::log("browser.open", serde_json::json!({"tab": key}));
        self.load_browser_tab(&worktree, cx);
        self.show_browser(cx);
        self.browser_wants_focus = true;
        self.save_browsers();
        cx.notify();
    }

    /// Read the worktree's tab on screen when it has nothing to show yet.
    fn load_browser_tab(&mut self, worktree: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.browsers.get_mut(worktree) else { return };
        let active = pane.active;
        let Some(tab) = pane.tabs.get_mut(active) else { return };
        if tab.preview.is_some() {
            return;
        }
        // Read once: "Reading…" until it lands.
        tab.preview = Some(Preview::Note("Reading…".into()));
        let (record, open) = (tab.record.clone(), tab.open.clone());
        let key = record.key();
        let worktree = worktree.to_string();
        cx.spawn(async move |this, cx| {
            let preview = cx.background_executor().spawn(async move { read(&record, open.as_ref()) }).await;
            let _ = this.update(cx, |w, cx| {
                if let Some(t) = w.browsers.get_mut(&worktree).and_then(|p| p.tabs.iter_mut().find(|t| t.record.key() == key)) {
                    t.preview = Some(preview);
                    cx.notify();
                }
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
        if let Some(p) = self.browsers.get_mut(worktree) {
            p.close(at);
            self.load_browser_tab(worktree, cx);
            self.browser_wants_focus = true;
            self.save_browsers();
        }
        cx.notify();
    }

    /// ⌘W with the keyboard in the Browser (and the Browser on screen) closes
    /// its tab on screen. False when the keyboard is elsewhere.
    pub(super) fn close_focused_browser_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.browser_on_screen() {
            return false;
        }
        let Some(wt) = self.browser_worktree() else { return false };
        let Some(pane) = self.browsers.get(&wt) else { return false };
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

    /// Show the Browser for an item just opened: the column, or in compact
    /// the drawer.
    fn show_browser(&mut self, cx: &mut Context<Self>) {
        if self.compact_active {
            self.browser_drawer_open = true;
        } else if !self.browser_visible {
            self.set_browser_visible(true, cx);
        }
    }

    fn set_browser_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.browser_visible = visible;
        user_config::set_later("browser_visible", serde_json::json!(visible));
        if !visible {
            self.browser_maximized = false;
        }
        cx.notify();
    }

    /// The toggle and ⇧⌘B: the column, or in compact the drawer. Hiding it
    /// with the keyboard in it hands the keyboard to the focused pane.
    pub(super) fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_keyboard = self.browser_worktree().and_then(|wt| self.browsers.get(&wt)).is_some_and(|p| p.focus.contains_focused(window, cx));
        if self.compact_active {
            self.browser_drawer_open = !self.browser_drawer_open;
        } else {
            let visible = !self.browser_visible;
            self.set_browser_visible(visible, cx);
        }
        if self.browser_on_screen() {
            if let Some(wt) = self.browser_worktree() {
                self.browser_pane(&wt, cx);
                self.load_browser_tab(&wt, cx);
            }
        } else if had_keyboard {
            self.needs_focus = true;
        }
        crate::notify::log("browser.toggle", serde_json::json!({"shown": self.browser_on_screen()}));
        cx.notify();
    }

    /// Give the Browser the keyboard once it is on screen.
    pub(super) fn focus_browser_if_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.browser_wants_focus || !self.browser_on_screen() {
            return;
        }
        let Some(wt) = self.browser_worktree() else { return };
        let focus = self.browser_pane(&wt, cx).focus.clone();
        window.focus(&focus);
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
        div().mr(px(2.)).child(
            chrome_icon(if filled { "minimize-2" } else { "maximize-2" }, filled)
                .id("maximize-browser")
                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.toggle_browser_maximized(cx))),
        )
    }

    /// The window's top-right toggle.
    pub(super) fn browser_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div().mr(px(8.)).child(
            chrome_icon("panel-right", self.browser_on_screen())
                .id("toggle-browser")
                .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_browser(window, cx))),
        )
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

        let mut tabs = div()
            .id("browser-tabs")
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
                d.child(div().ml(px(14.)).flex_1().font_family(SYSTEM).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child("Browser"))
            })
            .when(has_tabs, |d| d.child(div().ml(px(8.)).mr(px(6.)).h_full().flex_1().min_w_0().child(tabs)))
            .when(self.browser_docked(), |d| d.child(self.browser_maximize_button(cx)))
            .child(self.browser_toggle(cx))
            .when(!crate::platform::MAC && self.browser_docked(), |d| d.child(caption_buttons(maximized)));

        let empty = |text: &str| div().flex_1().flex().items_center().justify_center().font_family(SYSTEM).text_size(px(12.)).text_color(tokens::ink_faint()).child(text.to_string());
        let tab = pane.and_then(|p| p.tabs.get(p.active));
        let body = match (tab, tab.and_then(|t| t.preview.as_ref())) {
            (None, _) => self.browser_empty_page(worktree.as_deref(), cx),
            (Some(_), None) => empty("Reading…").into_any_element(),
            (Some(_), Some(Preview::Note(text))) => empty(text).into_any_element(),
            (Some(_), Some(Preview::Text(lines))) => {
                code_lines("browser-text", lines.iter().map(|l| (LineKind::Context, SharedString::from(l.clone()))).collect()).into_any_element()
            }
            (Some(_), Some(Preview::Diff(lines))) => code_lines("browser-diff", lines.iter().map(|(k, l)| (*k, SharedString::from(l.clone()))).collect()).into_any_element(),
        };
        let detail = tab.map(|t| t.detail());
        let focus = pane.map(|p| p.focus.clone());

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
                cx.listener(move |_, _: &MouseDownEvent, window, _| {
                    if let Some(f) = &focus {
                        window.focus(f);
                    }
                }),
            )
            .child(header)
            .when_some(detail, |d, detail| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .py(px(5.))
                        .font_family(SYSTEM)
                        .text_size(px(11.))
                        .text_color(tokens::ink_faint())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(detail),
                )
            })
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .into_any_element()
    }

    /// No tab open: what was opened here lately.
    fn browser_empty_page(&self, worktree: Option<&str>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let recent = worktree.and_then(|wt| self.browsers.get(wt)).map(|p| p.recent.clone()).unwrap_or_default();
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
                let symbol = if r.kind == "change" { "diff" } else { "file-text" };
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
                        .child(svg().path(icon(symbol)).size(px(14.)).flex_none().text_color(tokens::ink_faint()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(tokens::ink()).child(name))
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.open_record(r.clone(), None, cx))),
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
        assert_eq!(title_of(&Record::change("/w", "src/a.rs", false)), "Δ a.rs");
        let tab = BrowserTab { record: Record::change("/w", "src/a.rs", true), open: None, preview: None };
        assert_eq!(tab.detail(), "src/a.rs · committed");
    }

    #[test]
    fn closing_a_tab_keeps_the_right_one_on_screen() {
        let mk = |p: &str| BrowserTab { record: Record::file("/w", p), open: None, preview: None };
        let mut pane = Tabs { tabs: vec![mk("a"), mk("b"), mk("c")], active: 2, recent: vec![] };
        pane.close(0);
        assert_eq!(pane.active, 1, "c moved left and stays on screen");
        pane.close(1);
        assert_eq!(pane.active, 0, "closing the active one shows its left neighbour");
        pane.close(5);
        assert_eq!(pane.tabs.len(), 1);
        pane.close(0);
        assert!(pane.tabs.is_empty());
        assert_eq!(pane.state().active, None);
    }

    #[test]
    fn restoring_holds_the_tab_on_show_to_the_tabs_there_are() {
        let state = State { tabs: vec![Record::file("/w", "a"), Record::file("/w", "b")], active: Some(9), recent: vec![] };
        let tabs = Tabs::restored(Some(&state));
        assert_eq!(tabs.active, 1);
        assert!(tabs.tabs.iter().all(|t| t.preview.is_none()), "nothing is read until shown");
        assert_eq!(tabs.state().tabs, state.tabs);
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
