//! Making and removing worktrees from the fleet column, through seahelm-core
//! (`worktree.create` / `worktree.delete`):
//!
//! - a group's `+` (and a row's "New Worktree…") opens a sheet: what the
//!   agent should do, which agent; the core cuts a branch from the task,
//!   adds the worktree from the trunk and starts the agent in a session this
//!   client attaches when the worktree is opened, which it is at once;
//! - a row's right-click menu: open its pull request, new worktree, copy
//!   the path, show it in the file manager, delete it (asked first; the
//!   branch stays, and the core refuses while there is uncommitted work,
//!   before ending any session);
//! - a group's `×` takes the project off this client's list (asked first;
//!   nothing on disk changes).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    anchored, deferred, div, img, point, prelude::*, px, ClickEvent, Context, Entity, ExternalPaths,
    Focusable, FontWeight, Image, ImageFormat, MouseButton, MouseDownEvent, ObjectFit, Pixels,
    Point, PromptLevel, SharedString, Subscription, Window,
};

use super::{glyph, Workspace};
use crate::agents::AgentInfo;
use crate::core_client;
use crate::fleet;
use crate::image_paste;
use crate::notify;
use crate::platform;
use crate::text_input::{ImagesPasted, Submitted, TextInput};
use crate::theme;
use crate::tokens::{self, MONO, SYSTEM};
use crate::user_config;
use crate::worktree_git;

gpui::actions!(seahelm, [CancelSheet]);

thread_local! {
    /// The agent picked last, so the next sheet starts on it when available.
    static LAST_AGENT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

struct PendingImage {
    path: PathBuf,
    preview: Arc<Image>,
}

pub struct NewWorktree {
    project: String,
    project_name: String,
    input: Entity<TextInput>,
    images: Vec<PendingImage>,
    /// Wire ID of the selected available agent, or `None` if no agents are detected on PATH.
    agent: Option<&'static str>,
    busy: bool,
    error: Option<String>,
    _submit: Subscription,
    _paste_images: Subscription,
}

pub struct RowMenu {
    item: String,
    at: Point<Pixels>,
}

impl RowMenu {
    pub fn is_on(&self, item: &str) -> bool {
        self.item == item
    }
}

pub struct GroupMenu {
    project: String,
    project_name: String,
    branches: Vec<String>,
    current: Option<String>,
    auto_branch: Option<String>,
    at: Point<Pixels>,
}

impl Workspace {
    /// The project a worktree belongs to: its group's main checkout.
    pub(super) fn project_of(&self, item: &str) -> Option<(String, String)> {
        self.fleet
            .groups
            .iter()
            .find(|g| g.items.iter().any(|i| i.id == item))
            .filter(|g| !g.path.is_empty())
            .map(|g| (g.path.clone(), g.title.clone()))
    }

    pub(super) fn open_new_worktree(&mut self, project: String, project_name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.row_menu = None;
        self.group_menu = None;
        Self::refresh_agents(cx);
        let available: Vec<&AgentInfo> = self.agents.iter().filter(|a| a.detected).collect();
        let config_default = user_config::read()
            .get("default_agent")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let initial_agent = pick_initial_agent(
            &available,
            LAST_AGENT.with(|a| a.get()),
            config_default.as_deref(),
        );
        let input = cx.new(|cx| {
            let mut t = TextInput::new("Describe the task, or paste a screenshot…", cx);
            t.set_multiline(3, 8);
            t.set_accept_images(true);
            t.set_borderless(true);
            t
        });
        let submit = cx.subscribe(&input, |w, _, _: &Submitted, cx| w.create_worktree(cx));
        let paste_images = cx.subscribe(&input, |w, _, e: &ImagesPasted, cx| {
            w.attach_pasted_images(&e.0, cx);
        });
        window.focus(&input.focus_handle(cx), cx);
        notify::log("worktree.new.open", serde_json::json!({"project": project}));
        self.new_worktree = Some(NewWorktree {
            project,
            project_name,
            input,
            images: Vec::new(),
            agent: initial_agent,
            busy: false,
            error: None,
            _submit: submit,
            _paste_images: paste_images,
        });
        cx.notify();
    }

    pub(super) fn sync_new_worktree_agent(&mut self) {
        let Some(sheet) = self.new_worktree.as_mut() else { return };
        if sheet.agent.is_some() {
            return;
        }
        let available: Vec<&AgentInfo> = self.agents.iter().filter(|a| a.detected).collect();
        let config_default = user_config::read()
            .get("default_agent")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        sheet.agent = pick_initial_agent(
            &available,
            LAST_AGENT.with(|a| a.get()),
            config_default.as_deref(),
        );
    }

    fn attach_pasted_images(&mut self, pngs: &[Vec<u8>], cx: &mut Context<Self>) {
        let Some(sheet) = self.new_worktree.as_mut() else { return };
        if sheet.busy {
            return;
        }
        let mut first_err: Option<String> = None;
        for png in pngs {
            match image_paste::save_pasted_png(png) {
                Ok(path) => {
                    let preview = Arc::new(Image::from_bytes(ImageFormat::Png, png.clone()));
                    sheet.images.push(PendingImage { path, preview });
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            sheet.error = Some(err);
        } else {
            sheet.error = None;
        }
        cx.notify();
    }

    fn attach_dropped_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.new_worktree.as_ref().is_none_or(|s| s.busy) {
            return;
        }
        let (pngs, rest) = image_paste::split(paths);
        if !pngs.is_empty() {
            self.attach_pasted_images(&pngs, cx);
        }
        if !rest.is_empty() {
            if let Some(sheet) = &self.new_worktree {
                let extra: String = rest
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" ");
                sheet.input.update(cx, |input, cx| {
                    let cur = input.text();
                    let next = if cur.is_empty() {
                        extra
                    } else if cur.ends_with(|c: char| c.is_whitespace()) {
                        format!("{cur}{extra}")
                    } else {
                        format!("{cur} {extra}")
                    };
                    input.set_text(&next, cx);
                });
                window.focus(&sheet.input.focus_handle(cx), cx);
            }
        }
    }

    fn remove_pasted_image(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(sheet) = self.new_worktree.as_mut() else { return };
        if sheet.busy || index >= sheet.images.len() {
            return;
        }
        sheet.images.remove(index);
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_worktree.as_ref().is_some_and(|s| s.busy) {
            return;
        }
        self.new_worktree = None;
        self.refocus_terminal(window, cx);
        cx.notify();
    }

    fn create_worktree(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.new_worktree.as_mut() else { return };
        if sheet.busy {
            return;
        }
        let Some(agent) = sheet.agent else {
            sheet.error = Some("No supported AI agent found on PATH. Install an agent CLI first.".into());
            cx.notify();
            return;
        };
        let typed = sheet.input.read(cx).text().to_string();
        let image_paths: Vec<PathBuf> = sheet.images.iter().map(|i| i.path.clone()).collect();
        let task = image_paste::compose_task_with_images(&typed, &image_paths);
        if task.is_empty() {
            sheet.error = Some("Describe the task or paste a screenshot first.".into());
            cx.notify();
            return;
        }
        sheet.busy = true;
        sheet.error = None;
        let project = sheet.project.clone();
        // A folder project gets no worktree: the task runs in a new pane in
        // the folder, the session named for the leaf about to hold it — its
        // first, when nothing is open there yet, else the next split.
        let folder = self.fleet.groups.iter().any(|g| g.folder && g.path == project);
        let leaf = folder.then(|| {
            let panes = self.panes.get(&project);
            let first_free = panes.is_none_or(|p| p.views.is_empty() && p.tree.len() == 1)
                && seahelmd::client::connect(&crate::workspace::session_name(&project)).is_err();
            if first_free { 0 } else { panes.map(|p| p.tree.next_leaf()).unwrap_or(1) }
        });
        let session = leaf.map(|l| crate::workspace::pane_session(&project, l));
        notify::log("worktree.new.create", serde_json::json!({"project": project, "agent": agent, "folder": folder}));
        cx.spawn(async move |this, cx| {
            let made = cx.background_executor().spawn({
                let project = project.clone();
                async move { core_client::create_worktree(&project, &task, agent, session.as_deref()) }
            }).await;
            let snap = match &made {
                Ok(_) => Some(cx.background_executor().spawn(async { fleet::read() }).await),
                Err(_) => None,
            };
            let _ = this.update(cx, |w, cx| {
                match made {
                    Ok(path) => {
                        if let Some(snap) = snap {
                            w.fleet = snap;
                        }
                        w.new_worktree = None;
                        // The pane the core started the agent in.
                        if let Some(l) = leaf.filter(|l| *l != 0) {
                            let panes = w.panes.entry(project.clone()).or_default();
                            if panes.tree.next_leaf() == l {
                                panes.tree.split(crate::split::Axis::Horizontal);
                                w.save_layouts();
                            }
                        }
                        // Opened at once: its first pane attaches the session
                        // the core is holding, and the agent starts at its size.
                        let selected = resolve_fleet_id(&w.fleet, &path).unwrap_or(path);
                        w.selected = Some(selected);
                        w.needs_focus = true;
                        w.side_follow(cx);
                    }
                    Err(e) => {
                        if let Some(s) = w.new_worktree.as_mut() {
                            s.busy = false;
                            s.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_row_menu(&mut self, item: String, e: &MouseDownEvent, cx: &mut Context<Self>) {
        self.group_menu = None;
        self.row_menu = Some(RowMenu { item, at: e.position });
        cx.notify();
    }

    fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn open_group_menu(
        &mut self,
        project: String,
        project_name: String,
        e: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        let current = user_config::lookup_project_base(&self.project_base_branches, &project);
        let at = e.position;
        self.group_menu = Some(GroupMenu {
            project: project.clone(),
            project_name,
            branches: Vec::new(),
            current,
            auto_branch: None,
            at,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let repo = project.clone();
            let (branches, auto_branch) = cx
                .background_executor()
                .spawn(async move { (fleet::list_branches(&repo), fleet::origin_head_branch(&repo)) })
                .await;
            let _ = this.update(cx, |w, cx| {
                if let Some(m) = w.group_menu.as_mut().filter(|m| m.project == project) {
                    m.branches = branches;
                    m.auto_branch = auto_branch;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn close_group_menu(&mut self, cx: &mut Context<Self>) {
        if self.group_menu.take().is_some() {
            cx.notify();
        }
    }

    fn set_project_base_branch(&mut self, project: String, branch: Option<String>, cx: &mut Context<Self>) {
        let clean = branch
            .as_deref()
            .map(user_config::strip_origin)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match &clean {
            Some(b) => {
                self.project_base_branches.insert(project.clone(), b.clone());
            }
            None => {
                self.project_base_branches.remove(&project);
            }
        }
        user_config::set_project_base_branch_later(project.clone(), clean.clone());
        notify::log(
            "project.base_branch",
            serde_json::json!({"project": project, "branch": clean}),
        );
        self.close_group_menu(cx);
        // Update the main checkout row's subtitle immediately so switching
        // default base branch is reflected without waiting for the next poll.
        for group in &mut self.fleet.groups {
            if group.path == project {
                for item in &mut group.items {
                    if item.is_main {
                        item.subtitle = clean
                            .clone()
                            .or_else(|| (!item.branch.is_empty() && item.branch != "detached").then(|| item.branch.clone()))
                            .unwrap_or_else(|| "main".to_string());
                    }
                }
            }
        }
        // Clear cached git stats so the next poll recomputes against the new base.
        self.git.clear();
        cx.notify();
    }

    /// Asked first, with what the worktree holds: git refuses to remove one
    /// with uncommitted work, and its panes' sessions end.
    fn delete_worktree(&mut self, item: String, window: &mut Window, cx: &mut Context<Self>) {
        self.row_menu = None;
        let Some(it) = self.fleet.find(&item).cloned() else { return };
        if it.is_main || self.pending_worktrees.contains(&it.worktree_path) {
            return;
        }
        let worktree_path = it.worktree_path.clone();
        self.pending_worktrees.insert(worktree_path.clone());
        cx.notify();
        let panes = self.panes.get(&item).map_or(0, |p| p.views.len());
        cx.spawn_in(window, async move |this, cx| {
            let path = worktree_path.clone();
            let changes = cx.background_executor().spawn(async move { worktree_git::changes(&path) }).await;
            let detail = delete_detail(&it.branch, changes.uncommitted().count(), changes.committed().count(), panes);
            let answer = this.update_in(cx, |_, window, cx| {
                window.prompt(PromptLevel::Warning, &format!("Delete the worktree {}?", it.subtitle), Some(&detail), &["Delete", "Cancel"], cx)
            });
            let confirmed = match answer {
                Ok(rx) => rx.await == Ok(0),
                Err(_) => false,
            };
            if !confirmed {
                let _ = this.update(cx, |w, cx| {
                    w.pending_worktrees.remove(&worktree_path);
                    cx.notify();
                });
                return;
            }
            notify::log("worktree.delete", serde_json::json!({"path": worktree_path}));
            let path = worktree_path.clone();
            let done = cx.background_executor().spawn(async move { core_client::delete_worktree(&path) }).await;
            let snap = cx.background_executor().spawn(async { fleet::read() }).await;
            let _ = this.update_in(cx, |w, window, cx| {
                w.pending_worktrees.remove(&worktree_path);
                match done {
                    Ok(()) => {
                        w.forget_worktree(&item);
                        w.fleet = snap;
                    }
                    Err(e) => {
                        // Shown, not waited on: there is nothing to decide.
                        drop(window.prompt(PromptLevel::Critical, "The worktree was not deleted", Some(&e), &["OK"], cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A deleted worktree's panes and layout go; the selection moves to the
    /// first row left.
    fn forget_worktree(&mut self, item: &str) {
        self.panes.remove(item);
        self.save_layouts();
        if self.selected.as_deref() == Some(item) {
            self.selected = self.fleet.groups.iter().flat_map(|g| g.items.iter()).find(|i| i.id != item).map(|i| i.id.clone());
            self.needs_focus = true;
        }
    }

    pub(super) fn remove_project(&mut self, project: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("Remove {name} from the fleet?"),
            Some("Its worktrees and their sessions stay as they are; add the folder again to bring it back."),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            if let Err(e) = fleet::remove_project(&project) {
                eprintln!("seahelm-gpui: remove project: {e}");
                return;
            }
            let snap = cx.background_executor().spawn(async { fleet::read() }).await;
            let _ = this.update(cx, |w, cx| {
                w.fleet = snap;
                if w.selected.as_deref().is_some_and(|s| w.fleet.find(s).is_none()) {
                    w.selected = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: - drawing

    /// The sheet and the menu, over everything else.
    pub(super) fn overlays(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if let Some(sheet) = self.rename_sheet(cx) {
            return Some(sheet);
        }
        if self.new_worktree.is_some() {
            return Some(self.new_worktree_sheet(window, cx).into_any_element());
        }
        if let Some(popover) = self.share_popover(cx) {
            return Some(popover);
        }
        if let Some(menu) = self.pane_menu_view(cx) {
            return Some(menu);
        }
        if let Some(menu) = self.group_menu.as_ref() {
            return Some(self.group_menu_view(menu, cx).into_any_element());
        }
        self.row_menu.as_ref().map(|m| self.row_menu_view(m, cx).into_any_element())
    }

    fn new_worktree_sheet(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = &self.new_worktree else { return div().into_any_element() };
        let available: Vec<&AgentInfo> = self.agents.iter().filter(|a| a.detected).collect();
        let input_focused = s.input.focus_handle(cx).is_focused(window);
        let input_handle = s.input.focus_handle(cx);

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(glyph("git-branch", 12., tokens::accent()))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::ink())
                    .child("New worktree"),
            )
            .child(div().flex_1())
            .child(
                div()
                    .max_w(px(180.))
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .bg(tokens::row_hover())
                    .border_1()
                    .border_color(tokens::hairline())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .child(glyph("folder", 9.5, tokens::ink_dim()))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(MONO)
                            .text_size(px(11.))
                            .text_color(tokens::ink_dim())
                            .child(s.project_name.clone()),
                    ),
            )
            .child(
                div()
                    .id("sheet-close-x")
                    .size(px(22.))
                    .flex_none()
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!s.busy, |d| {
                        d.cursor_pointer()
                            .hover(|st| st.bg(tokens::row_hover()))
                            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.close_sheet(window, cx)))
                    })
                    .child(glyph("x", 11., tokens::ink_faint())),
            );

        // Unified composer box: borderless multiline TextInput + pasted image thumbnail strip.
        let mut composer = div()
            .id("new-worktree-composer")
            .w_full()
            .px(px(11.))
            .py(px(9.))
            .rounded(px(8.))
            .bg(theme::rgb(theme::bg()))
            .border_1()
            .border_color(if input_focused {
                tokens::alpha(tokens::accent(), 0.72)
            } else {
                tokens::hairline()
            })
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.focus(&input_handle, cx);
            })
            .child(s.input.clone());

        if !s.images.is_empty() {
            let mut thumbs = div()
                .pt(px(8.))
                .border_t_1()
                .border_color(tokens::hairline())
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.));
            for (idx, item) in s.images.iter().enumerate() {
                let preview = item.preview.clone();
                let busy = s.busy;
                thumbs = thumbs.child(
                    div()
                        .id(SharedString::from(format!("new-wt-img-{idx}")))
                        .relative()
                        .size(px(48.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(tokens::hairline())
                        .bg(tokens::row_hover())
                        .child(
                            img(preview)
                                .size_full()
                                .object_fit(ObjectFit::Cover),
                        )
                        .when(!busy, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("new-wt-img-rm-{idx}")))
                                    .absolute()
                                    .top(px(2.))
                                    .right(px(2.))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(tokens::alpha(gpui::rgb(0x000000), 0.72))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|st| st.bg(tokens::danger()))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                        w.remove_pasted_image(idx, cx);
                                    }))
                                    .child(glyph("x", 8.5, gpui::rgb(0xffffff))),
                            )
                        }),
                );
            }
            let count = s.images.len();
            thumbs = thumbs.child(
                div()
                    .text_size(px(11.))
                    .text_color(tokens::ink_faint())
                    .child(format!("{count} image{}", if count == 1 { "" } else { "s" })),
            );
            composer = composer.child(thumbs);
        }

        // Available agents detected on PATH (no longer dumping all 13 uninstalled agents).
        let agent_section = if available.is_empty() {
            div()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(7.))
                .bg(tokens::alpha(tokens::attention(), 0.08))
                .border_1()
                .border_color(tokens::alpha(tokens::attention(), 0.30))
                .text_size(px(11.5))
                .text_color(tokens::attention())
                .child("No installed AI agents detected on PATH.")
                .into_any_element()
        } else {
            let mut pills = div().flex().flex_row().flex_wrap().gap(px(6.));
            for info in &available {
                let id = info.wire_id();
                let on = s.agent == Some(id);
                let busy = s.busy;
                pills = pills.child(
                    div()
                        .id(SharedString::from(format!("agent-{id}")))
                        .px(px(10.))
                        .h(px(28.))
                        .rounded(px(7.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .border_1()
                        .border_color(if on {
                            tokens::alpha(tokens::accent(), 0.72)
                        } else {
                            tokens::hairline()
                        })
                        .bg(if on {
                            tokens::alpha(tokens::accent(), 0.14)
                        } else {
                            tokens::alpha(tokens::ink(), 0.03)
                        })
                        .text_size(px(12.))
                        .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if on { tokens::ink() } else { tokens::ink_dim() })
                        .when(!busy, |d| {
                            d.cursor_pointer()
                                .when(!on, |d| d.hover(|st| st.bg(tokens::row_hover()).text_color(tokens::ink())))
                                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                    if let Some(s) = w.new_worktree.as_mut() {
                                        s.agent = Some(id);
                                        LAST_AGENT.with(|a| a.set(Some(id)));
                                        cx.notify();
                                    }
                                }))
                        })
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(if on { tokens::accent() } else { tokens::ink_faint() })
                                .child(info.glyph()),
                        )
                        .child(info.agent.display_name()),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::ink_faint())
                        .child("AGENT"),
                )
                .child(pills)
                .into_any_element()
        };

        let paste_hint = if platform::MAC {
            "⌘V image · ⇧↵ newline · ↵ create"
        } else {
            "Ctrl+V image · ⇧↵ newline · ↵ create"
        };
        let can_create = !s.busy && s.agent.is_some();

        let card = div()
            .w(px(480.))
            .p(px(16.))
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
            .key_context("NewWorktreeSheet")
            .on_action(cx.listener(|w, _: &CancelSheet, window, cx| w.close_sheet(window, cx)))
            .on_drop::<ExternalPaths>(cx.listener(|w, paths: &ExternalPaths, window, cx| {
                w.attach_dropped_paths(paths.paths(), window, cx);
            }))
            // Clicks inside the card stay inside it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(composer)
            .when_some(s.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .bg(tokens::alpha(tokens::danger(), 0.10))
                        .border_1()
                        .border_color(tokens::alpha(tokens::danger(), 0.30))
                        .text_size(px(11.5))
                        .text_color(tokens::danger())
                        .child(e),
                )
            })
            .child(agent_section)
            .child(div().h(px(1.)).w_full().bg(tokens::hairline()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(11.)).text_color(tokens::ink_faint()).child(paste_hint))
                    .child(
                        sheet_button("sheet-cancel", "Cancel", false, s.busy)
                            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.close_sheet(window, cx))),
                    )
                    .child(
                        sheet_button("sheet-create", if s.busy { "Creating…" } else { "Create" }, true, !can_create)
                            .when(can_create, |d| {
                                d.on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.create_worktree(cx)))
                            }),
                    ),
            );
        deferred(
            div()
                .id("sheet-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(tokens::alpha(gpui::rgb(0x000000), 0.42))
                .flex()
                .items_start()
                .justify_center()
                .pt(px(84.))
                .on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| w.close_sheet(window, cx)))
                .child(card),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn row_menu_view(&self, m: &RowMenu, cx: &mut Context<Self>) -> impl IntoElement {
        let item = self.fleet.find(&m.item).cloned();
        let pr = item.as_ref().and_then(|i| self.prs.get(&i.worktree_path)).filter(|p| !p.url.is_empty()).map(|p| (p.url.clone(), p.number));
        let project = self.project_of(&m.item);
        let mut menu = div()
            .min_w(px(210.))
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(it) = item.clone() {
            if let Some((url, number)) = pr {
                menu = menu.child(menu_item("menu-pr", &format!("Open Pull Request #{number}"), false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                    cx.open_url(&url);
                    w.close_row_menu(cx);
                })));
            }
            if let Some((path, name)) = project {
                menu = menu.child(menu_item("menu-new", "New Worktree…", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                    w.open_new_worktree(path.clone(), name.clone(), window, cx)
                })));
            }
            let edit = it.worktree_path.clone();
            menu = menu.child(menu_item("menu-editor", "Open in Editor", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                w.close_row_menu(cx);
                if !open_in_editor(&edit) {
                    drop(window.prompt(
                        PromptLevel::Info,
                        "No supported editor found",
                        Some("Install VS Code, Cursor or Zed (with its command on PATH) to use Open in Editor."),
                        &["OK"],
                        cx,
                    ));
                }
            })));
            let copy = it.worktree_path.clone();
            menu = menu.child(menu_item("menu-copy", "Copy Path", false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                w.close_row_menu(cx);
            })));
            let reveal = it.worktree_path.clone();
            menu = menu.child(menu_item("menu-reveal", reveal_label(), false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.reveal_path(std::path::Path::new(&reveal));
                w.close_row_menu(cx);
            })));
            menu = menu.child(div().my(px(4.)).h(px(1.)).bg(tokens::hairline()));
            menu = menu.child(self.label_row(&it.worktree_path, cx));
            menu = menu.child(div().my(px(4.)).h(px(1.)).bg(tokens::hairline()));
            if it.is_main {
                menu = menu.child(menu_item("menu-delete", "Delete Worktree…", false).opacity(0.4).child(
                    div().ml(px(6.)).text_size(px(11.)).text_color(tokens::ink_faint()).child("main checkout"),
                ));
            } else if self.pending_worktrees.contains(&it.worktree_path) {
                menu = menu.child(menu_item("menu-delete", "Deleting…", false).opacity(0.4));
            } else {
                let id = it.id.clone();
                menu = menu.child(menu_item("menu-delete", "Delete Worktree…", true).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                    w.delete_worktree(id.clone(), window, cx)
                })));
            }
        }
        deferred(
            div()
                .id("menu-backdrop")
                // Rows under the menu keep their hover off while it is open.
                .occlude()
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|w, _, _, cx| w.close_row_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|w, _, _, cx| w.close_row_menu(cx)))
                .child(anchored().position(point(m.at.x, m.at.y)).snap_to_window().child(menu)),
        )
        .with_priority(1)
    }

    fn group_menu_view(&self, m: &GroupMenu, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = div()
            .min_w(px(220.))
            .max_w(px(280.))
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        menu = menu.child(
            div()
                .px(px(14.))
                .py(px(4.))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens::ink_faint())
                .child("Default Base Branch"),
        );

        let auto_label = match &m.auto_branch {
            Some(b) => format!("Auto ({b})"),
            None => "Auto (origin/HEAD)".into(),
        };
        let proj_auto = m.project.clone();
        menu = menu.child(
            menu_item("gmenu-base-auto", &auto_label, false)
                .child(div().flex_1())
                .when(m.current.is_none(), |d| d.child(glyph("check", 11., tokens::accent())))
                .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                    w.set_project_base_branch(proj_auto.clone(), None, cx);
                })),
        );

        if !m.branches.is_empty() {
            let mut branch_list = div()
                .id("gmenu-branches")
                .max_h(px(210.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            for (bi, branch) in m.branches.iter().enumerate() {
                let is_selected = m.current.as_deref() == Some(branch.as_str());
                let proj = m.project.clone();
                let b_val = branch.clone();
                branch_list = branch_list.child(
                    menu_item(SharedString::from(format!("gmenu-base-{bi}")), branch, false)
                        .font_family(MONO)
                        .text_size(px(11.5))
                        .child(div().flex_1())
                        .when(is_selected, |d| d.child(glyph("check", 11., tokens::accent())))
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                            w.set_project_base_branch(proj.clone(), Some(b_val.clone()), cx);
                        })),
                );
            }
            menu = menu
                .child(div().my(px(4.)).h(px(1.)).bg(tokens::hairline()))
                .child(branch_list);
        }

        let proj_rm = m.project.clone();
        let name_rm = m.project_name.clone();
        menu = menu
            .child(div().my(px(4.)).h(px(1.)).bg(tokens::hairline()))
            .child(menu_item("gmenu-remove", "Close Project…", true).on_click(cx.listener(
                move |w, _: &ClickEvent, window, cx| {
                    w.close_group_menu(cx);
                    w.remove_project(proj_rm.clone(), name_rm.clone(), window, cx);
                },
            )));

        deferred(
            div()
                .id("group-menu-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|w, _, _, cx| w.close_group_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|w, _, _, cx| w.close_group_menu(cx)))
                .child(anchored().position(point(m.at.x, m.at.y)).snap_to_window().child(menu)),
        )
        .with_priority(1)
    }
}

impl Workspace {
    /// Label: None, then the eight swatches, the current one ringed (the
    /// macOS row menu's Label submenu, flat).
    fn label_row(&self, path: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        use crate::labels::{self, Label};
        let current = self.labels.get(path).copied();
        let mut row = div().mx(px(5.)).px(px(9.)).h(px(26.)).flex().flex_row().items_center().gap(px(6.)).child(div().text_color(tokens::ink()).child("Label")).child(div().flex_1());
        let swatch = |id: String, on: bool| {
            div()
                .id(gpui::SharedString::from(id))
                .size(px(16.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_1()
                .border_color(if on { tokens::ink() } else { gpui::transparent_black().into() })
        };
        let choices: Vec<Option<Label>> = std::iter::once(None).chain(Label::ALL.into_iter().map(Some)).collect();
        for choice in choices {
            let p = path.to_string();
            let id = format!("label-{}-{}", choice.map_or("none", |l| l.key()), path);
            let mut s = swatch(id, choice == current);
            s = match choice {
                Some(l) => s.child(div().size(px(10.)).rounded(px(2.5)).bg(l.colour())),
                None => s.child(div().text_size(px(11.)).text_color(tokens::ink_faint()).child("⊘")),
            };
            row = row.child(s.on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                if let Err(e) = labels::set(&p, choice) {
                    eprintln!("seahelm-gpui: label {p}: {e}");
                }
                match choice {
                    Some(l) => {
                        w.labels.insert(p.clone(), l);
                    }
                    None => {
                        w.labels.remove(&p);
                    }
                }
                w.close_row_menu(cx);
            })));
        }
        row.into_any_element()
    }
}

/// The worktree in the first editor whose command is on PATH, as the macOS
/// app's Open in Editor tries VS Code, Cursor, Zed in turn.
fn open_in_editor(path: &str) -> bool {
    for editor in ["cursor", "code", "zed", "subl"] {
        let spawned = if cfg!(windows) {
            crate::platform::command("cmd").args(["/C", editor, path]).spawn()
        } else {
            std::process::Command::new(editor).arg(path).spawn()
        };
        match spawned {
            Ok(mut child) if cfg!(windows) => {
                // `cmd` starts even when the editor is missing; its exit says.
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    return true;
                }
            }
            Ok(_) => return true,
            Err(_) => continue,
        }
    }
    false
}

/// What the delete prompt says: what goes, what stays, what git will refuse.
fn delete_detail(branch: &str, uncommitted: usize, committed: usize, panes: usize) -> String {
    let mut lines = Vec::new();
    if uncommitted > 0 {
        lines.push(format!(
            "{uncommitted} uncommitted file{}: it will not be deleted until they are committed or discarded.",
            if uncommitted == 1 { "" } else { "s" }
        ));
    }
    if panes > 0 {
        lines.push(format!("Its {panes} pane{} and their sessions end.", if panes == 1 { "" } else { "s" }));
    }
    let keep = if branch.is_empty() || branch == "detached" { "Its commits stay in the repository.".to_string() } else { format!("The branch {branch} stays.") };
    lines.push(if committed > 0 {
        format!("{keep} It has work the trunk lacks ({committed} file{}).", if committed == 1 { "" } else { "s" })
    } else {
        keep
    });
    lines.join("\n")
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(windows) {
        "Show in Explorer"
    } else {
        "Open Folder"
    }
}

fn menu_item(id: impl Into<gpui::ElementId>, label: &str, danger: bool) -> gpui::Stateful<gpui::Div> {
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

pub(super) fn sheet_button(id: &'static str, label: &str, primary: bool, busy: bool) -> gpui::Stateful<gpui::Div> {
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

/// Find the fleet item `path` names, matching slash differences on Windows
/// (git prints `C:/…`, while paths joined on Windows may carry `\`).
pub(super) fn resolve_fleet_id(fleet: &fleet::Snapshot, path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    if let Some(it) = fleet.find(path) {
        return Some(it.id.clone());
    }
    let norm = |s: &str| {
        let s = s.replace('\\', "/");
        let s = s.strip_prefix("//?/").unwrap_or(&s);
        let s = s.trim_end_matches('/');
        if cfg!(windows) { s.to_ascii_lowercase() } else { s.to_string() }
    };
    let want = norm(path);
    fleet
        .groups
        .iter()
        .flat_map(|g| g.items.iter())
        .find(|i| norm(&i.worktree_path) == want)
        .map(|i| i.id.clone())
}

/// Pick the initial agent for a new-worktree sheet from only the installed
/// agents: last picked in this session → configured `default_agent` → first
/// available on PATH.
fn pick_initial_agent(
    available: &[&AgentInfo],
    last_picked: Option<&'static str>,
    config_default: Option<&str>,
) -> Option<&'static str> {
    if let Some(last) = last_picked {
        if available.iter().any(|a| a.wire_id() == last) {
            return Some(last);
        }
    }
    if let Some(cfg) = config_default {
        if let Some(found) = available.iter().find(|a| a.wire_id().eq_ignore_ascii_case(cfg)) {
            return Some(found.wire_id());
        }
    }
    available.first().map(|a| a.wire_id())
}

#[cfg(test)]
mod tests {
    use super::{delete_detail, pick_initial_agent, resolve_fleet_id};
    use crate::agents::AgentInfo;
    use crate::fleet::{Group, Item, Snapshot};
    use seahelm_core_types::AgentType;

    #[test]
    fn picks_only_installed_agents_with_sensible_fallback() {
        let grok = AgentInfo { agent: AgentType::Grok, detected: true };
        let agy = AgentInfo { agent: AgentType::Antigravity, detected: true };
        let avail = [&grok, &agy];

        // Prefers last picked when still available.
        assert_eq!(pick_initial_agent(&avail, Some("antigravity"), Some("grok")), Some("antigravity"));
        // Falls back to configured default when last picked is not installed.
        assert_eq!(pick_initial_agent(&avail, Some("claudeCode"), Some("antigravity")), Some("antigravity"));
        // Falls back to first available when neither last picked nor config is installed.
        assert_eq!(pick_initial_agent(&avail, Some("claudeCode"), Some("codex")), Some("grok"));
        // Empty when no agents are installed.
        assert_eq!(pick_initial_agent(&[], Some("claudeCode"), Some("grok")), None);
    }

    #[test]
    fn the_delete_prompt_says_what_goes_and_what_stays() {
        assert_eq!(delete_detail("task/x", 0, 0, 0), "The branch task/x stays.");
        let d = delete_detail("task/x", 2, 3, 1);
        assert!(d.starts_with("2 uncommitted files: it will not be deleted"));
        assert!(d.contains("Its 1 pane and their sessions end."));
        assert!(d.ends_with("The branch task/x stays. It has work the trunk lacks (3 files)."));
        assert_eq!(delete_detail("detached", 1, 0, 2).lines().count(), 3);
    }

    #[test]
    fn created_worktree_matches_fleet_across_slash_styles() {
        let snap = Snapshot {
            groups: vec![Group {
                title: "seahelm".into(),
                path: "C:/w/seahelm".into(),
                items: vec![Item {
                    id: "C:/w/seahelm-worktrees/task/fix".into(),
                    worktree_path: "C:/w/seahelm-worktrees/task/fix".into(),
                    ..Item::default()
                }],
                folder: false,
            }],
            error: None,
        };
        assert_eq!(
            resolve_fleet_id(&snap, r"C:/w\seahelm-worktrees\task/fix").as_deref(),
            Some("C:/w/seahelm-worktrees/task/fix")
        );
    }
}
