//! The selected worktree's Files, in the left column in place of the fleet,
//! as the macOS app's `WorktreeSidePanelViewController` (the sidebar
//! header's folder button): the worktree's files as git sees them (tracked,
//! and untracked but not ignored), as a tree. Picking a file asks the
//! workspace to open it (`OpenRequested`), in the worktree's Browser column
//! (`browser`).
//!
//! Files are read off the UI thread, when the panel opens or on ↻.

use std::collections::BTreeSet;

use gpui::{
    div, prelude::*, px, svg, uniform_list, ClickEvent, Context, EventEmitter, FontWeight, Rgba, SharedString, Window,
};

use crate::assets::icon;
use crate::tokens::{self, MONO, SYSTEM};
use crate::worktree_git::{self as wg, TreeRow};

const HEADER_H: f32 = 34.0;
const ROW_H: f32 = 22.0;
const LINE_H: f32 = 17.0;

/// The panel asks its owner to close it (its ×): the fleet comes back.
pub struct CloseRequested;

/// A file to open in the Browser.
#[derive(Clone, Debug)]
pub enum OpenItem {
    File { worktree: String, path: String },
}

pub struct OpenRequested(pub OpenItem);

pub struct SidePanel {
    worktree: Option<String>,
    visible: bool,
    files: Vec<String>,
    files_for: Option<String>,
    expanded: BTreeSet<String>,
    rows: Vec<TreeRow>,
    /// Bumped whenever the worktree changes, so a read that finishes for the
    /// old one is dropped.
    generation: u64,
}

impl EventEmitter<CloseRequested> for SidePanel {}
impl EventEmitter<OpenRequested> for SidePanel {}

impl SidePanel {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self { worktree: None, visible: false, files: Vec::new(), files_for: None, expanded: BTreeSet::new(), rows: Vec::new(), generation: 0 }
    }

    /// On screen, for `worktree`.
    pub fn show(&mut self, worktree: Option<String>, cx: &mut Context<Self>) {
        self.visible = true;
        self.set_worktree(worktree, cx);
        self.load_files(cx);
        cx.notify();
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        cx.notify();
    }

    /// Follow the selection; nothing to do while hidden beyond noting it.
    pub fn set_worktree(&mut self, worktree: Option<String>, cx: &mut Context<Self>) {
        if self.worktree == worktree {
            return;
        }
        self.worktree = worktree;
        self.generation += 1;
        self.expanded.clear();
        self.files.clear();
        self.rows.clear();
        self.files_for = None;
        if self.visible {
            self.load_files(cx);
        }
        cx.notify();
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let Some(wt) = self.worktree.clone() else { return };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let path = wt.clone();
            let files = cx.background_executor().spawn(async move { wg::files(&path) }).await;
            let _ = this.update(cx, |p, cx| {
                if p.generation == generation {
                    p.files = files;
                    p.files_for = Some(wt);
                    p.rebuild_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rebuild_rows(&mut self) {
        self.rows = wg::tree_rows(&self.files, &self.expanded);
    }

    fn refresh(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.load_files(cx);
        cx.notify();
    }

    fn toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn open_file(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(worktree) = self.worktree.clone() else { return };
        cx.emit(OpenRequested(OpenItem::File { worktree, path: rel }));
    }
}

impl Render for SidePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.worktree.is_some() { self.files_view(cx).into_any_element() } else { self.empty("Pick a worktree").into_any_element() };
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                panel_header("Files")
                    .child(small_icon("refresh-cw", "side-refresh").on_click(cx.listener(Self::refresh)))
                    .child(small_icon("x", "side-close").on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(CloseRequested)))),
            )
            .child(div().h(px(1.)).w_full().bg(tokens::hairline()))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}

impl SidePanel {
    fn empty(&self, text: &str) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .font_family(SYSTEM)
            .text_size(px(12.))
            .text_color(tokens::ink_faint())
            .child(text.to_string())
    }

    fn files_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.files_for.is_none() {
            return self.empty("Reading files…").into_any_element();
        }
        if self.rows.is_empty() {
            return self.empty("No files").into_any_element();
        }
        uniform_list(
            "side-files",
            self.rows.len(),
            cx.processor(|p: &mut Self, range: std::ops::Range<usize>, _window, cx| {
                range
                    .filter_map(|ix| p.rows.get(ix).cloned().map(|r| (ix, r)))
                    .map(|(ix, r)| {
                        let path = r.path.clone();
                        let is_dir = r.is_dir;
                        div()
                            .id(("side-file", ix))
                            .h(px(ROW_H))
                            .pl(px(10. + r.depth as f32 * 14.))
                            .pr(px(10.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(tokens::row_hover()))
                            .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                                if is_dir {
                                    p.toggle_dir(path.clone(), cx)
                                } else {
                                    p.open_file(path.clone(), cx)
                                }
                            }))
                            .child(if r.is_dir {
                                glyph(if r.expanded { "chevron-down" } else { "chevron-right" }, 10., tokens::ink_faint()).into_any_element()
                            } else {
                                div().w(px(12.)).flex_none().into_any_element()
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(SYSTEM)
                                    .text_size(px(12.))
                                    .text_color(if r.is_dir { tokens::ink() } else { tokens::ink_dim() })
                                    .child(r.name.clone()),
                            )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .into_any_element()
    }

}

/// A left-column panel's title row: its name; the caller adds its buttons,
/// which go to the right.
pub fn panel_header(title: &str) -> gpui::Div {
    div()
        .h(px(HEADER_H))
        .flex_none()
        .px(px(10.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .child(div().font_family(SYSTEM).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child(title.to_string()))
        .child(div().flex_1())
}

/// A file's lines, drawn only where on screen; long lines are cut at the
/// panel's edge.
pub fn code_lines(id: &'static str, lines: Vec<SharedString>) -> impl IntoElement {
    uniform_list(id, lines.len(), move |range, _window, _cx| {
        range
            .filter_map(|ix| lines.get(ix).cloned())
            .map(|text| {
                div()
                    .h(px(LINE_H))
                    .px(px(10.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(tokens::ink_dim())
                    .child(if text.is_empty() { SharedString::from(" ") } else { text })
            })
            .collect()
    })
    .flex_1()
    .py(px(4.))
}

fn glyph(name: &str, size: f32, colour: Rgba) -> gpui::Svg {
    svg().path(icon(name)).size(px(size * 1.2)).flex_none().text_color(colour)
}

pub fn small_icon(name: &str, id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .occlude()
        .size(px(24.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(tokens::row_hover()))
        .child(glyph(name, 12., tokens::chrome_icon()))
}
