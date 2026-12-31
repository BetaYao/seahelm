//! The selected worktree's Files, in the left column in place of the fleet,
//! as the macOS app's `WorktreeSidePanelViewController` and
//! `FileTreeOutlineController`: directory-by-directory listing via
//! `seahelm-core`'s `fs.dir` (falling back to local disk), with hidden-file
//! toggle and the full right-click context menu (New File, New Canvas, New
//! Folder, Rename, Duplicate, Move to Trash, Reveal in Finder/Explorer, Copy
//! Path, Copy Relative Path, Show/Hide Hidden Files, Refresh).
//!
//! Picking a file asks the workspace to open it (`OpenRequested`), in the
//! worktree's Browser column (`browser`).

use std::collections::{BTreeSet, HashMap};

use gpui::{
    anchored, deferred, div, point, prelude::*, px, svg, uniform_list, ClickEvent, ClipboardItem, Context, Entity,
    EventEmitter, Focusable, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, PromptLevel, Rgba, SharedString,
    Subscription, Window,
};

use crate::assets::icon;
use crate::text_input::{Submitted, TextInput};
use crate::tokens::{self, MONO, SYSTEM};
use crate::worktree_git::{self as wg, DirEntry, TreeRow};
use crate::workspace::CancelSheet;

const HEADER_H: f32 = 34.0;
const ROW_H: f32 = 22.0;
#[allow(dead_code)]
const LINE_H: f32 = 17.0;

/// The panel asks its owner to close it (its ×): the fleet comes back.
pub struct CloseRequested;

/// A file to open in the Browser.
#[derive(Clone, Debug)]
pub enum OpenItem {
    File { worktree: String, path: String },
}

pub struct OpenRequested(pub OpenItem);

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileMenuTarget {
    path: String,
    is_dir: bool,
}

struct FileMenu {
    /// The clicked row, or `None` when right-clicking empty space (root).
    target: Option<FileMenuTarget>,
    at: Point<Pixels>,
}

#[derive(Clone, Debug)]
enum PromptKind {
    NewFile { dir: String },
    NewCanvas { dir: String },
    NewFolder { dir: String },
    Rename { path: String, parent: String, is_dir: bool, current: String },
}

impl PromptKind {
    fn title(&self) -> &'static str {
        match self {
            Self::NewFile { .. } => "New File",
            Self::NewCanvas { .. } => "New Canvas",
            Self::NewFolder { .. } => "New Folder",
            Self::Rename { .. } => "Rename",
        }
    }

    fn placeholder(&self) -> String {
        match self {
            Self::NewFile { .. } => "untitled.txt".into(),
            Self::NewCanvas { .. } => "untitled.excalidraw".into(),
            Self::NewFolder { .. } => "untitled folder".into(),
            Self::Rename { current, .. } => current.clone(),
        }
    }

    fn initial(&self) -> Option<&str> {
        match self {
            Self::Rename { current, .. } => Some(current.as_str()),
            _ => None,
        }
    }

    fn confirm_label(&self) -> &'static str {
        match self {
            Self::Rename { .. } => "Rename",
            _ => "Create",
        }
    }
}

struct FilePrompt {
    kind: PromptKind,
    input: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    _submit: Subscription,
}

pub struct SidePanel {
    worktree: Option<String>,
    visible: bool,
    show_hidden: bool,
    entries: HashMap<String, Vec<DirEntry>>,
    entries_for: Option<String>,
    expanded: BTreeSet<String>,
    rows: Vec<TreeRow>,
    menu: Option<FileMenu>,
    prompt: Option<FilePrompt>,
    /// Bumped whenever the worktree or hidden setting changes, so a listing
    /// that finishes for an older state is dropped.
    generation: u64,
}

impl EventEmitter<CloseRequested> for SidePanel {}
impl EventEmitter<OpenRequested> for SidePanel {}

impl SidePanel {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            worktree: None,
            visible: false,
            show_hidden: false,
            entries: HashMap::new(),
            entries_for: None,
            expanded: BTreeSet::new(),
            rows: Vec::new(),
            menu: None,
            prompt: None,
            generation: 0,
        }
    }

    /// On screen, for `worktree`.
    pub fn show(&mut self, worktree: Option<String>, cx: &mut Context<Self>) {
        self.visible = true;
        self.set_worktree(worktree, cx);
        self.refresh_listed(None, cx);
        cx.notify();
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.menu = None;
        self.prompt = None;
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
        self.entries.clear();
        self.rows.clear();
        self.entries_for = None;
        self.menu = None;
        self.prompt = None;
        if self.visible {
            self.refresh_listed(None, cx);
        }
        cx.notify();
    }

    /// Reload the root and every currently expanded directory off the UI
    /// thread, keeping open folders expanded. When `then_expand` is given,
    /// that directory is also listed and expanded once loaded.
    fn refresh_listed(&mut self, then_expand: Option<String>, cx: &mut Context<Self>) {
        let Some(wt) = self.worktree.clone() else { return };
        if let Some(dir) = then_expand.as_ref().filter(|d| !d.is_empty()) {
            self.expanded.insert(dir.clone());
        }
        let mut dirs: BTreeSet<String> = self.expanded.clone();
        dirs.insert(String::new());
        let dirs: Vec<String> = dirs.into_iter().collect();
        let generation = self.generation;
        let show_hidden = self.show_hidden;
        cx.spawn(async move |this, cx| {
            let wt_bg = wt.clone();
            let listed = cx
                .background_executor()
                .spawn(async move {
                    let mut out = HashMap::with_capacity(dirs.len());
                    for rel in dirs {
                        let abs = wg::join_rel(&wt_bg, &rel);
                        out.insert(rel, wg::dir_entries(&abs, show_hidden));
                    }
                    out
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if p.generation == generation && p.worktree.as_deref() == Some(wt.as_str()) {
                    p.entries = listed;
                    p.entries_for = Some(wt);
                    p.rebuild_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_dir(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(wt) = self.worktree.clone() else { return };
        let generation = self.generation;
        let show_hidden = self.show_hidden;
        cx.spawn(async move |this, cx| {
            let abs = wg::join_rel(&wt, &rel);
            let list = cx.background_executor().spawn(async move { wg::dir_entries(&abs, show_hidden) }).await;
            let _ = this.update(cx, |p, cx| {
                if p.generation == generation && p.worktree.as_deref() == Some(wt.as_str()) {
                    p.entries.insert(rel, list);
                    p.rebuild_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rebuild_rows(&mut self) {
        self.rows = wg::tree_rows_from_dirs(&self.entries, &self.expanded);
    }

    fn refresh(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.refresh_listed(None, cx);
        cx.notify();
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.generation += 1;
        self.refresh_listed(None, cx);
        cx.notify();
    }

    fn toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.expanded.remove(&path) {
            self.rebuild_rows();
            cx.notify();
            return;
        }
        self.expanded.insert(path.clone());
        if self.entries.contains_key(&path) {
            self.rebuild_rows();
            cx.notify();
        } else {
            self.rebuild_rows();
            self.load_dir(path, cx);
            cx.notify();
        }
    }

    fn open_file(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(worktree) = self.worktree.clone() else { return };
        cx.emit(OpenRequested(OpenItem::File { worktree, path: rel }));
    }

    fn open_menu(&mut self, target: Option<FileMenuTarget>, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(FileMenu { target, at });
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn target_dir(target: Option<&FileMenuTarget>) -> String {
        match target {
            Some(t) if t.is_dir => t.path.clone(),
            Some(t) => parent_dir(&t.path),
            None => String::new(),
        }
    }

    fn open_prompt(&mut self, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let placeholder = kind.placeholder();
        let initial = kind.initial().map(str::to_string);
        let input = cx.new(|cx| {
            let mut t = TextInput::new(placeholder, cx);
            if let Some(val) = initial {
                t.set_text(&val, cx);
            }
            t
        });
        let submit = cx.subscribe(&input, |p, _, _: &Submitted, cx| p.submit_prompt(cx));
        window.focus(&input.focus_handle(cx), cx);
        self.prompt = Some(FilePrompt { kind, input, busy: false, error: None, _submit: submit });
        cx.notify();
    }

    fn close_prompt(&mut self, cx: &mut Context<Self>) {
        if self.prompt.as_ref().is_some_and(|p| p.busy) {
            return;
        }
        if self.prompt.take().is_some() {
            cx.notify();
        }
    }

    fn submit_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(wt) = self.worktree.clone() else { return };
        let Some(prompt) = self.prompt.as_mut() else { return };
        if prompt.busy {
            return;
        }
        let raw = prompt.input.read(cx).text().to_string();
        let name = match wg::validate_entry_name(&raw) {
            Ok(n) => n,
            Err(e) => {
                prompt.error = Some(e);
                cx.notify();
                return;
            }
        };
        let kind = prompt.kind.clone();
        if let PromptKind::Rename { ref current, .. } = kind {
            if &name == current {
                self.prompt = None;
                cx.notify();
                return;
            }
        }
        prompt.busy = true;
        prompt.error = None;
        cx.notify();

        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let wt_bg = wt.clone();
            let kind_bg = kind.clone();
            let name_bg = name.clone();
            let result: Result<(String, Option<String>, Option<(String, String)>), String> = cx
                .background_executor()
                .spawn(async move {
                    match kind_bg {
                        PromptKind::NewFile { dir } => {
                            let rel = join_rel_str(&dir, &name_bg);
                            wg::create_file(&wg::join_rel(&wt_bg, &rel), "")?;
                            Ok((dir, None, None))
                        }
                        PromptKind::NewCanvas { dir } => {
                            let final_name = if wg::is_canvas(&name_bg) {
                                name_bg
                            } else {
                                format!("{name_bg}.excalidraw")
                            };
                            let rel = join_rel_str(&dir, &final_name);
                            wg::create_file(&wg::join_rel(&wt_bg, &rel), wg::EMPTY_CANVAS_SCENE)?;
                            Ok((dir, Some(rel), None))
                        }
                        PromptKind::NewFolder { dir } => {
                            let rel = join_rel_str(&dir, &name_bg);
                            wg::create_dir(&wg::join_rel(&wt_bg, &rel))?;
                            Ok((dir, None, None))
                        }
                        PromptKind::Rename { path, parent, is_dir, .. } => {
                            let new_rel = join_rel_str(&parent, &name_bg);
                            wg::rename_entry(&wg::join_rel(&wt_bg, &path), &wg::join_rel(&wt_bg, &new_rel))?;
                            let remapped = is_dir.then_some((path, new_rel));
                            Ok((parent, None, remapped))
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                match result {
                    Ok((dir_to_expand, open_rel, remapped)) => {
                        p.prompt = None;
                        if p.generation == generation && p.worktree.as_deref() == Some(wt.as_str()) {
                            if let Some((old_dir, new_dir)) = remapped {
                                remap_expanded(&mut p.expanded, &old_dir, &new_dir);
                            }
                            let expand = (!dir_to_expand.is_empty()).then_some(dir_to_expand);
                            p.refresh_listed(expand, cx);
                            if let Some(rel) = open_rel {
                                p.open_file(rel, cx);
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(pr) = p.prompt.as_mut() {
                            pr.busy = false;
                            pr.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn duplicate_target(&mut self, target: FileMenuTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(wt) = self.worktree.clone() else { return };
        let parent = parent_dir(&target.path);
        let full = wg::join_rel(&wt, &target.path);
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_executor().spawn(async move { wg::duplicate_entry(&full) }).await;
            let _ = this.update_in(cx, |p, window, cx| {
                match res {
                    Ok(_) => {
                        if p.generation == generation && p.worktree.as_deref() == Some(wt.as_str()) {
                            let expand = (!parent.is_empty()).then_some(parent);
                            p.refresh_listed(expand, cx);
                        }
                    }
                    Err(e) => {
                        drop(window.prompt(PromptLevel::Warning, "Operation failed", Some(&e), &["OK"], cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trash_target(&mut self, target: FileMenuTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(wt) = self.worktree.clone() else { return };
        let parent = parent_dir(&target.path);
        let full = wg::join_rel(&wt, &target.path);
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_executor().spawn(async move { wg::trash_entry(&full) }).await;
            let _ = this.update_in(cx, |p, window, cx| {
                match res {
                    Ok(()) => {
                        if p.generation == generation && p.worktree.as_deref() == Some(wt.as_str()) {
                            if target.is_dir {
                                prune_expanded(&mut p.expanded, &target.path);
                            }
                            let expand = (!parent.is_empty()).then_some(parent);
                            p.refresh_listed(expand, cx);
                        }
                    }
                    Err(e) => {
                        drop(window.prompt(PromptLevel::Warning, "Operation failed", Some(&e), &["OK"], cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SidePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.worktree.is_some() {
            self.files_view(cx).into_any_element()
        } else {
            self.empty("Pick a worktree").into_any_element()
        };
        let mut root = div()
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|p, e: &MouseDownEvent, _, cx| {
                            if p.worktree.is_some() {
                                p.open_menu(None, e.position, cx);
                            }
                        }),
                    )
                    .child(body),
            );
        if let Some(menu) = self.menu_view(cx) {
            root = root.child(menu);
        }
        if let Some(sheet) = self.prompt_view(cx) {
            root = root.child(sheet);
        }
        root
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
        if self.entries_for.is_none() {
            return self.empty("Reading files…").into_any_element();
        }
        if self.rows.is_empty() {
            return self.empty("No files").into_any_element();
        }
        let menu_target = self.menu.as_ref().and_then(|m| m.target.as_ref()).map(|t| t.path.clone());
        uniform_list(
            "side-files",
            self.rows.len(),
            cx.processor(move |p: &mut Self, range: std::ops::Range<usize>, _window, cx| {
                range
                    .filter_map(|ix| p.rows.get(ix).cloned().map(|r| (ix, r)))
                    .map(|(ix, r)| {
                        let path = r.path.clone();
                        let ctx_path = r.path.clone();
                        let is_dir = r.is_dir;
                        let dotfile = r.name.starts_with('.');
                        let menu_on = menu_target.as_deref() == Some(r.path.as_str());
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
                            .when(menu_on, |d| d.bg(tokens::row_hover()))
                            .hover(|s| s.bg(tokens::row_hover()))
                            .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                                if is_dir {
                                    p.toggle_dir(path.clone(), cx)
                                } else {
                                    p.open_file(path.clone(), cx)
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    p.open_menu(Some(FileMenuTarget { path: ctx_path.clone(), is_dir }), e.position, cx);
                                }),
                            )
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
                                    .text_color(if dotfile {
                                        tokens::ink_faint()
                                    } else if r.is_dir {
                                        tokens::ink()
                                    } else {
                                        tokens::ink_dim()
                                    })
                                    .child(r.name.clone()),
                            )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .into_any_element()
    }

    /// Context menu aligned with macOS `FileTreeOutlineController.menuNeedsUpdate`.
    fn menu_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let m = self.menu.as_ref()?;
        let wt = self.worktree.as_ref()?.clone();
        let target_dir = Self::target_dir(m.target.as_ref());
        let (dir_file, dir_canvas, dir_folder) = (target_dir.clone(), target_dir.clone(), target_dir);

        let mut menu = div()
            .min_w(px(200.))
            .py(px(5.))
            .rounded(px(8.))
            .bg(tokens::sidebar_tint())
            .border_1()
            .border_color(tokens::separator())
            .shadow_lg()
            .flex()
            .flex_col()
            .font_family(SYSTEM)
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(menu_item("fm-new-file", "New File", false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                p.open_prompt(PromptKind::NewFile { dir: dir_file.clone() }, window, cx);
            })))
            .child(menu_item("fm-new-canvas", "New Canvas", false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                p.open_prompt(PromptKind::NewCanvas { dir: dir_canvas.clone() }, window, cx);
            })))
            .child(menu_item("fm-new-folder", "New Folder", false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                p.open_prompt(PromptKind::NewFolder { dir: dir_folder.clone() }, window, cx);
            })));

        if let Some(target) = m.target.clone() {
            let current = target.path.rsplit('/').next().unwrap_or(&target.path).to_string();
            let parent = parent_dir(&target.path);
            let rename_target = target.clone();
            let dup_target = target.clone();
            let trash_target = target.clone();
            let reveal_path = wg::join_rel(&wt, &target.path);
            let copy_full = reveal_path.to_string_lossy().into_owned();
            let copy_rel = target.path.clone();

            menu = menu
                .child(menu_separator())
                .child(menu_item("fm-rename", "Rename", false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                    p.open_prompt(
                        PromptKind::Rename {
                            path: rename_target.path.clone(),
                            parent: parent.clone(),
                            is_dir: rename_target.is_dir,
                            current: current.clone(),
                        },
                        window,
                        cx,
                    );
                })))
                .child(menu_item("fm-duplicate", "Duplicate", false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                    p.duplicate_target(dup_target.clone(), window, cx);
                })))
                .child(menu_item("fm-trash", "Move to Trash", true).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                    p.trash_target(trash_target.clone(), window, cx);
                })))
                .child(menu_separator())
                .child(menu_item("fm-reveal", reveal_label(), false).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                    cx.reveal_path(&reveal_path);
                    p.close_menu(cx);
                })))
                .child(menu_item("fm-copy-path", "Copy Path", false).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_full.clone()));
                    p.close_menu(cx);
                })))
                .child(menu_item("fm-copy-rel", "Copy Relative Path", false).on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_rel.clone()));
                    p.close_menu(cx);
                })));
        }

        let hidden_label = if self.show_hidden { "Hide Hidden Files" } else { "Show Hidden Files" };
        menu = menu
            .child(menu_separator())
            .child(menu_item("fm-hidden", hidden_label, false).on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                p.close_menu(cx);
                p.toggle_hidden(cx);
            })))
            .child(menu_item("fm-refresh", "Refresh", false).on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                p.close_menu(cx);
                p.refresh_listed(None, cx);
                cx.notify();
            })));

        Some(
            deferred(
                div()
                    .id("file-menu-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(|p, _, _, cx| p.close_menu(cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(|p, _, _, cx| p.close_menu(cx)))
                    .child(anchored().position(point(m.at.x, m.at.y)).snap_to_window().child(menu)),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn prompt_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.prompt.as_ref()?;
        let subtitle = match &s.kind {
            PromptKind::NewFile { dir } | PromptKind::NewCanvas { dir } | PromptKind::NewFolder { dir } => {
                if dir.is_empty() {
                    "In worktree root".to_string()
                } else {
                    format!("In {dir}")
                }
            }
            PromptKind::Rename { path, .. } => format!("Renaming {path}"),
        };
        let card = div()
            .w(px(360.))
            .p(px(18.))
            .rounded(px(12.))
            .bg(tokens::sidebar_tint())
            .border_1()
            .border_color(tokens::separator())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(12.))
            .font_family(SYSTEM)
            .text_size(px(12.5))
            .key_context("FilePromptSheet")
            .on_action(cx.listener(|p, _: &CancelSheet, _, cx| p.close_prompt(cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child(s.kind.title()))
            .child(div().text_color(tokens::ink_dim()).child(subtitle))
            .child(s.input.clone())
            .when_some(s.error.clone(), |d, e| d.child(div().text_color(tokens::danger()).child(e)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.))
                    .child(sheet_button("fp-cancel", "Cancel", false, s.busy).on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.close_prompt(cx))))
                    .child(sheet_button("fp-ok", s.kind.confirm_label(), true, s.busy).on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.submit_prompt(cx)))),
            );
        Some(
            deferred(
                div()
                    .id("file-prompt-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(tokens::alpha(gpui::rgb(0x000000), 0.35))
                    .flex()
                    .items_start()
                    .justify_center()
                    .pt(px(90.))
                    .on_mouse_down(MouseButton::Left, cx.listener(|p, _, _, cx| p.close_prompt(cx)))
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

fn parent_dir(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

fn join_rel_str(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn remap_expanded(expanded: &mut BTreeSet<String>, old_dir: &str, new_dir: &str) {
    let prefix = format!("{old_dir}/");
    let updated: BTreeSet<String> = expanded
        .iter()
        .map(|p| {
            if p == old_dir {
                new_dir.to_string()
            } else if let Some(rest) = p.strip_prefix(&prefix) {
                format!("{new_dir}/{rest}")
            } else {
                p.clone()
            }
        })
        .collect();
    *expanded = updated;
}

fn prune_expanded(expanded: &mut BTreeSet<String>, removed_dir: &str) {
    let prefix = format!("{removed_dir}/");
    expanded.retain(|p| p != removed_dir && !p.starts_with(&prefix));
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(windows) {
        "Show in Explorer"
    } else {
        "Open Folder"
    }
}

fn menu_item(id: &'static str, label: &str, danger: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .mx(px(5.))
        .px(px(9.))
        .h(px(24.))
        .rounded(px(5.))
        .flex()
        .flex_row()
        .items_center()
        .cursor_pointer()
        .text_color(if danger { tokens::danger() } else { tokens::ink() })
        .hover(|s| s.bg(tokens::row_hover()))
        .child(label.to_string())
}

fn menu_separator() -> gpui::Div {
    div().my(px(4.)).h(px(1.)).bg(tokens::hairline())
}

fn sheet_button(id: &'static str, label: &str, primary: bool, busy: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(14.))
        .h(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(primary, |d| d.bg(tokens::accent()).text_color(gpui::rgb(0xffffff)).font_weight(FontWeight::SEMIBOLD))
        .when(!primary, |d| d.border_1().border_color(tokens::hairline()).text_color(tokens::ink()))
        .when(busy, |d| d.opacity(0.6))
        .child(label.to_string())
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
#[allow(dead_code)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_dir_picks_dir_or_file_parent_or_root() {
        assert_eq!(SidePanel::target_dir(None), "");
        assert_eq!(
            SidePanel::target_dir(Some(&FileMenuTarget { path: "src".into(), is_dir: true })),
            "src"
        );
        assert_eq!(
            SidePanel::target_dir(Some(&FileMenuTarget { path: "src/ui/view.rs".into(), is_dir: false })),
            "src/ui"
        );
        assert_eq!(
            SidePanel::target_dir(Some(&FileMenuTarget { path: "README.md".into(), is_dir: false })),
            ""
        );
    }

    #[test]
    fn remap_and_prune_expanded_update_subtrees() {
        let mut expanded: BTreeSet<String> = ["src", "src/ui", "src/ui/sub", "src2", "docs"]
            .into_iter()
            .map(String::from)
            .collect();
        remap_expanded(&mut expanded, "src", "app");
        assert!(expanded.contains("app"));
        assert!(expanded.contains("app/ui"));
        assert!(expanded.contains("app/ui/sub"));
        assert!(expanded.contains("src2"), "sibling prefix must not be rewritten");
        assert!(!expanded.contains("src"));

        prune_expanded(&mut expanded, "app");
        assert!(!expanded.contains("app"));
        assert!(!expanded.contains("app/ui"));
        assert!(expanded.contains("src2"));
        assert!(expanded.contains("docs"));
    }
}
