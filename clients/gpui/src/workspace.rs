//! The main window, laid out as the macOS app's dashboard: the fleet column
//! on the left as navigator, the selected worktree's terminal on the right.
//! Measurements and colours are the AppKit originals' (MACOS-SPEC.md).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    KeyDownEvent,
    actions, div, percentage, prelude::*, px, relative, svg, App, ClickEvent, Context, Entity,
    FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions,
    Pixels, Rgba, SharedString, Subscription, Transformation, Window, WindowControlArea,
};

use crate::agents::{self, AgentInfo};
use crate::app_menu;
use crate::assets::icon;
use crate::core_client::{self, WorktreeState};
use crate::notify;
use crate::fleet::{self, Dot, GitStats, Group, Grouping, Item, Snapshot};
use crate::gateway_page::GatewayPage;
use crate::settings_page::{self, SettingsPage, SettingsSection};
use crate::updater::{self, UpdateController, UpdateState};
use crate::platform;
use crate::session;
#[path = "worktree_menu.rs"]
mod worktree_menu;
#[path = "pane_extras.rs"]
mod pane_extras;
#[path = "share_popover.rs"]
mod share_popover;
#[path = "pane_menu.rs"]
mod pane_menu;
#[path = "browser.rs"]
mod browser;
#[path = "first_mate_panel.rs"]
mod first_mate_panel;
#[path = "first_mate_chat.rs"]
mod first_mate_chat;
pub use worktree_menu::CancelSheet;
use worktree_menu::{GroupMenu, NewWorktree, RowMenu};
use crate::schedules_panel::{self, SchedulesPanel};
use crate::side_panel::{self, SidePanel};

/// What the left column shows in place of the fleet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SideTab {
    /// The selected worktree's files (`side_panel`).
    Files,
    /// First Mate's schedules, the same whatever is selected.
    Schedules,
}
use crate::split::{Axis, Direction, LeafId, Rect, SplitTree};
use crate::terminal_view::TerminalView;
use crate::theme;
use crate::watchdog;
use crate::tokens::{self, MONO, SYSTEM};

const SIDEBAR_DEFAULT: f32 = 300.0;
const SIDEBAR_MIN: f32 = 200.0;
const HEADER_H: f32 = 40.0;
/// Compact drawer: sidebar width cap as a share of the window.
const DRAWER_MAX_SHARE: f32 = 0.85;
/// A split divider's grab strip, centred on its 1pt line.
const DIVIDER_HIT: f32 = 16.0;

actions!(
    seahelm,
    [
        SplitRight,
        SplitDown,
        ClosePane,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        ZoomPane,
        ResizePaneLeft,
        ResizePaneRight,
        ResizePaneUp,
        ResizePaneDown,
        EqualizeSplit,
        NextWorktree,
        PrevWorktree,
        ToggleSidebar,
        ToggleFirstMate,
        CommandPalette,
        NewWorktreeHere,
        ToggleSettings,
        ToggleBrowser
    ]
);

/// Workspace shortcuts from `platform::Shortcut` (the single source of truth
/// shared with the pane context menu).
pub fn bind_keys(cx: &mut App) {
    use gpui::KeyBinding;
    use platform::Shortcut as S;
    let mut bindings = vec![
        KeyBinding::new(S::SplitRight.binding(), SplitRight, None),
        KeyBinding::new(S::SplitDown.binding(), SplitDown, None),
        KeyBinding::new(S::ClosePane.binding(), ClosePane, None),
        KeyBinding::new(S::FocusPaneLeft.binding(), FocusPaneLeft, None),
        KeyBinding::new(S::FocusPaneRight.binding(), FocusPaneRight, None),
        KeyBinding::new(S::FocusPaneUp.binding(), FocusPaneUp, None),
        KeyBinding::new(S::FocusPaneDown.binding(), FocusPaneDown, None),
        KeyBinding::new(S::ZoomPane.binding(), ZoomPane, None),
        KeyBinding::new(S::ResizePaneLeft.binding(), ResizePaneLeft, None),
        KeyBinding::new(S::ResizePaneRight.binding(), ResizePaneRight, None),
        KeyBinding::new(S::ResizePaneUp.binding(), ResizePaneUp, None),
        KeyBinding::new(S::ResizePaneDown.binding(), ResizePaneDown, None),
        KeyBinding::new(S::EqualizeSplit.binding(), EqualizeSplit, None),
        KeyBinding::new(S::ToggleSidebar.binding(), ToggleSidebar, None),
        KeyBinding::new(S::ToggleFirstMate.binding(), ToggleFirstMate, None),
        KeyBinding::new(S::CommandPalette.binding(), CommandPalette, None),
        KeyBinding::new(S::NewWorktreeHere.binding(), NewWorktreeHere, None),
        KeyBinding::new(S::ToggleSettings.binding(), ToggleSettings, None),
        KeyBinding::new(S::ToggleBrowser.binding(), ToggleBrowser, None),
        KeyBinding::new(S::NextWorktree.binding(), NextWorktree, None),
        KeyBinding::new(S::PrevWorktree.binding(), PrevWorktree, None),
    ];
    for extra in S::EqualizeSplit.extra_bindings() {
        bindings.push(KeyBinding::new(extra, EqualizeSplit, None));
    }
    cx.bind_keys(bindings);
    cx.bind_keys([
        KeyBinding::new("escape", CancelSheet, Some("NewWorktreeSheet")),
        KeyBinding::new("escape", CancelSheet, Some("RenamePaneSheet")),
        KeyBinding::new("escape", CancelSheet, Some("FilePromptSheet")),
    ]);
}

/// A worktree's panes: the split tree, kept across launches, and a
/// terminal per leaf, each on a seahelmd session of its own.
#[derive(Default)]
struct Panes {
    tree: SplitTree,
    views: HashMap<LeafId, Entity<TerminalView>>,
    /// Put to sleep from the pane menu: no terminal attached, the session
    /// running on in seahelmd until the pane is woken (the macOS app's
    /// Sleep Pane, which frees the surface the same way).
    asleep: std::collections::HashSet<LeafId>,
    _subscriptions: Vec<Subscription>,
}

impl Panes {
    /// The tree as it is saved: None when it is a single pane.
    fn saved_tree(&self) -> Option<SplitTree> {
        (self.tree.len() > 1).then(|| self.tree.clone())
    }
}

/// A divider being dragged.
struct SplitDrag {
    worktree: String,
    path: Vec<bool>,
    axis: Axis,
    area: Rect,
}

pub struct Workspace {
    fleet: Snapshot,
    git: HashMap<String, GitStats>,
    selected: Option<String>,
    panes: HashMap<String, Panes>,
    split_drag: Option<SplitDrag>,
    grouping: Grouping,
    /// Nothing has had the keyboard yet: the first frame with a terminal
    /// gives it the focused pane, so typing works without a click.
    needs_focus: bool,
    /// Whether the window's activation is being reported to the core yet.
    watching_activation: bool,
    /// When keys or the mouse in this window were last told to the core
    /// (`client.activity`, at most once a minute; only that, never what).
    activity_reported: Option<Instant>,
    sidebar_width: f32,
    /// Live sidebar visibility (may be forced off by compact).
    sidebar_visible: bool,
    /// User preference for the sidebar; compact enter/exit does not overwrite this.
    user_sidebar_visible: bool,
    /// Narrow-window compact presentation (not persisted).
    compact_active: bool,
    /// The panes' body as last laid out (window coordinates), for divider drags.
    body_rect: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<Pixels>>>>,
    dragging_divider: bool,
    divider_hover: bool,
    focus: FocusHandle,
    memory: Option<u64>,
    /// seahelm-core's view of the worktrees it has panes in; where it has
    /// one, it decides the row's dot.
    core: HashMap<String, WorktreeState>,
    /// Each worktree's pull request, from the core (`pr.list`).
    prs: HashMap<String, core_client::Pr>,
    /// Claude's and Codex's rate limits (`usage.summary`), at the column's foot.
    usage: Vec<core_client::UsageReadout>,
    /// What waits on the user, from the core (`cards.changed`).
    cards: Vec<core_client::Card>,
    /// Per card, the `fresh_at` last announced, so a card pops once per ask.
    cards_announced: HashMap<String, f64>,
    cards_loaded: bool,
    window_active: bool,
    /// Cards being answered or dismissed, and the ones that failed (with
    /// why): a card is not done until the core takes it off the list.
    card_submits: HashMap<String, Submit>,
    /// The floating First Mate conversation & cards panel (anchored bottom-left).
    first_mate_panel: first_mate_panel::FirstMatePanel,
    /// What the core says about First Mate; None while it does not answer.
    first_mate: Option<core_client::FirstMate>,
    /// The running spinner's step (see `SPIN_STEP`).
    spin_phase: u8,
    /// Settings is on its Telegram or Pairing page (seahelm-gateway's): the
    /// gateway page polls only while this is set.
    gateway_open: bool,
    gateway_page: Entity<GatewayPage>,
    /// seahelm-gateway has been silent past the watchdog's grace
    /// (`watchdog::WARN_AFTER`): the dock says so beside First Mate's state,
    /// as the island's `GW` badge does. (A silent core already reads as
    /// "Core offline" there.)
    gateway_silent: bool,
    /// The left column shows Files or Schedules in place of the fleet
    /// (None: the fleet).
    side_tab: Option<SideTab>,
    side_panel: Entity<SidePanel>,
    schedules_panel: Entity<SchedulesPanel>,
    _side_closed: [Subscription; 2],
    /// The "New worktree" sheet, while open.
    new_worktree: Option<NewWorktree>,
    /// A row's right-click menu, while open.
    row_menu: Option<RowMenu>,
    /// A project group header's right-click menu, while open.
    group_menu: Option<GroupMenu>,
    /// Per-project default base branch overrides (`project_base_branches` in `config.json`).
    project_base_branches: HashMap<String, String>,
    /// The "Rename pane" sheet, while open.
    rename_pane: Option<pane_extras::RenamePane>,
    /// Settings is in the main area.
    settings_open: bool,
    /// The Settings page on show, kept across closing and reopening.
    settings_section: SettingsSection,
    settings_page: Entity<SettingsPage>,
    /// In-app update state (Windows/Linux; idle on macOS where Sparkle owns updates).
    updater: Entity<UpdateController>,
    _updater_sub: Subscription,
    /// What the core knows about each pane, by session (`pane_extras`).
    pane_facts: pane_extras::Facts,
    /// Each worktree's colour label, by path (`labels`).
    labels: HashMap<String, crate::labels::Label>,
    /// A pane's right-click menu, while it is open.
    pane_menu: Option<pane_menu::PaneMenu>,
    /// The share button's popover, while it is open.
    share: Option<share_popover::SharePopover>,
    /// The lifetime picked last, so the next link starts there.
    share_lifetime: crate::gateway_client::Lifetime,
    /// Who is at work on a pane through the core, by session.
    presence: HashMap<String, pane_extras::Presence>,
    /// Pane and destination pairs already forked automatically
    /// (`pane_extras::auto_fork_key`), so the original pane, still filed
    /// where it was, is not forked there again. In memory, as the macOS
    /// app's record is.
    auto_forked: std::collections::HashSet<String>,
    /// When this window started (`fleet::now`): only a location the core
    /// heard of since then forks a pane by itself.
    started_at: f64,
    /// The worktree and leaf shown alone (zoomed), if any.
    zoomed: Option<(String, LeafId)>,
    /// Worktrees currently being assessed or deleted: row shows a muted
    /// spinner and dimmed labels, matching macOS `DashboardOverviewView`.
    pending_worktrees: std::collections::HashSet<String>,
    /// AI agents for the empty right panel (PATH scan; refreshed on activate).
    agents: Vec<AgentInfo>,
    /// Each worktree's Browser built this run, by worktree path (`browser`).
    browsers: HashMap<String, browser::BrowserPane>,
    /// Every worktree's Browser as kept on disk (`browser_store`).
    browser_saved: HashMap<String, crate::browser_store::State>,
    /// Its preferred width (`browser_width`).
    browser_width: f32,
    browser_drawer_open: bool,
    /// An item was opened: the Browser takes the keyboard once on screen.
    browser_wants_focus: bool,
    dragging_browser: bool,
    browser_divider_hover: bool,
    /// The Browser fills the window in the terminal's place (not kept).
    browser_maximized: bool,
    /// Pending notification focus target waiting for the fleet to finish loading.
    pending_focus: Option<notify::FocusTarget>,
}


/// `client.activity` at most this often.
const ACTIVITY_EVERY: Duration = Duration::from_secs(60);
impl Workspace {
    pub fn new(window: &mut Window, initial_focus: Option<notify::FocusTarget>, cx: &mut Context<Self>) -> Self {
        let side_panel = cx.new(SidePanel::new);
        let schedules_panel = cx.new(SchedulesPanel::new);
        let updater = cx.new(UpdateController::new);
        let updater_sub = cx.subscribe(&updater, |_, _, _: &updater::StateChanged, cx| cx.notify());
        let settings_page = cx.new(|cx| SettingsPage::new(updater.clone(), cx));
        cx.subscribe(&settings_page, |w, _, _: &settings_page::ThemeChanged, cx| {
            w.refresh_pane_themes(cx);
            cx.notify();
        })
        .detach();
        let side_closed = [
            cx.subscribe(&side_panel, |w, _, _: &side_panel::CloseRequested, cx| w.set_side(None, cx)),
            cx.subscribe(&schedules_panel, |w, _, _: &schedules_panel::CloseRequested, cx| w.set_side(None, cx)),
        ];
        cx.subscribe(&schedules_panel, |w, _, e: &schedules_panel::OpenWorktree, cx| w.open_worktree(e.0.clone(), cx)).detach();
        cx.subscribe(&side_panel, |w, _, e: &side_panel::OpenRequested, cx| {
            w.close_drawer();
            w.open_in_browser(e.0.clone(), cx)
        })
        .detach();
        let first_mate_panel = first_mate_panel::FirstMatePanel::new(cx);
        let this = Self {
            fleet: Snapshot::default(),
            git: HashMap::new(),
            selected: None,
            panes: load_layouts()
                .into_iter()
                .map(|(id, tree)| (id, Panes { tree, ..Panes::default() }))
                .collect(),
            split_drag: None,
            grouping: Grouping::default(),
            needs_focus: true,
            watching_activation: false,
            activity_reported: None,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_visible: true,
            user_sidebar_visible: true,
            compact_active: false,
            body_rect: Default::default(),
            dragging_divider: false,
            divider_hover: false,
            focus: cx.focus_handle(),
            memory: None,
            core: HashMap::new(),
            prs: HashMap::new(),
            usage: Vec::new(),
            cards: Vec::new(),
            cards_announced: HashMap::new(),
            cards_loaded: false,
            card_submits: HashMap::new(),
            first_mate_panel,
            first_mate: None,
            gateway_silent: false,
            spin_phase: 0,
            window_active: true,
            gateway_open: false,
            gateway_page: cx.new(GatewayPage::new),
            side_tab: None,
            side_panel,
            schedules_panel,
            _side_closed: side_closed,
            new_worktree: None,
            row_menu: None,
            group_menu: None,
            project_base_branches: crate::user_config::project_base_branches(),
            rename_pane: None,
            settings_open: false,
            settings_section: SettingsSection::General,
            settings_page,
            updater,
            _updater_sub: updater_sub,
            pane_facts: HashMap::new(),
            share: None,
            pane_menu: None,
            labels: crate::labels::load(),
            share_lifetime: crate::gateway_client::Lifetime::Day,
            presence: HashMap::new(),
            auto_forked: Default::default(),
            started_at: fleet::now(),
            zoomed: None,
            pending_worktrees: Default::default(),
            agents: Vec::new(),
            browsers: HashMap::new(),
            browser_saved: crate::browser_store::load(),
            browser_width: crate::user_config::read()
                .get("browser_width")
                .and_then(serde_json::Value::as_f64)
                .map_or(browser::DEFAULT_BROWSER, |w| w as f32),
            browser_drawer_open: false,
            browser_wants_focus: false,
            dragging_browser: false,
            browser_divider_hover: false,
            browser_maximized: false,
            pending_focus: initial_focus,
        };
        Self::listen_focus(window, cx);
        Self::refresh_agents(cx);
        Self::poll_pane_facts(cx);
        Self::poll_core(cx);
        Self::listen_core(cx);
        Self::listen_first_mate_messages(cx);
        Self::poll_usage(cx);
        notify::log("launch", serde_json::json!({"version": updater::current_version()}));
        Self::poll_fleet(cx);
        Self::poll_git(cx);
        Self::poll_memory(cx);
        // The time labels move on their own.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        // The running spinner steps on this clock, and only while a row is
        // running. A GPUI animation instead asks for a frame every vsync and
        // repaints the whole window with it: ~20% CPU for one spinning dot.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SPIN_STEP).await;
            let alive = this.update(cx, |w, cx| {
                let fm_busy = w.first_mate.as_ref().is_some_and(|f| f.enabled && f.activity == "thinking");
                let updater_busy = {
                    let u = w.updater.read(cx);
                    u.banner_visible()
                        && matches!(
                            u.state(),
                            UpdateState::Downloading { .. } | UpdateState::Verifying(_) | UpdateState::Installing(_)
                        )
                };
                let running = fm_busy
                    || updater_busy
                    || !w.pending_worktrees.is_empty()
                    || w.display_groups(fleet::now()).iter().any(|g| g.items.iter().any(|i| i.dot() == Dot::Running));
                if running {
                    w.spin_phase = (w.spin_phase + 1) % SPIN_STEPS;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        this
    }

    /// Scan installed agent binaries off the UI thread so startup, window
    /// activation, and opening the New Worktree sheet never block on PATH I/O.
    pub(super) fn refresh_agents(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let scanned = cx.background_executor().spawn(async { agents::scan() }).await;
            let _ = this.update(cx, |w, cx| {
                if w.agents != scanned {
                    w.agents = scanned;
                    w.sync_new_worktree_agent();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The fleet, every two seconds, read off the main thread.
    fn poll_fleet(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut last_paths: Option<Vec<String>> = None;
            let mut last_layouts: Option<serde_json::Map<String, serde_json::Value>> = None;
            loop {
                let snap = cx.background_executor().spawn(async { fleet::read() }).await;
                // Labels set in the macOS app show here within a poll.
                let labels = cx.background_executor().spawn(async { crate::labels::load() }).await;
                // The core watches the PRs of every worktree listed, panes or not.
                let paths: Vec<String> =
                    snap.groups.iter().flat_map(|g| g.items.iter().map(|i| i.worktree_path.clone())).collect();
                if last_paths.as_ref() != Some(&paths) {
                    last_paths = Some(paths.clone());
                    cx.background_executor().spawn(async move { core_client::set_worktrees(&paths) }).await;
                }
                let next_layouts = this.update(cx, |w, cx| {
                    let mut changed = w.fleet != snap || w.labels != labels;
                    if changed {
                        w.fleet = snap;
                        w.labels = labels;
                    }
                    if w.selected.is_none() {
                        if let Some(id) = w.fleet.groups.iter().flat_map(|g| g.items.first()).next().map(|i| i.id.clone()) {
                            w.selected = Some(id);
                            w.side_follow(cx);
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                    w.core_layouts()
                });
                let Ok(layouts) = next_layouts else { break };
                if last_layouts.as_ref() != Some(&layouts) {
                    last_layouts = Some(layouts.clone());
                    cx.background_executor().spawn(async move { core_client::set_layouts(layouts) }).await;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    /// seahelm-core: started if needed, then read every two seconds.
    fn poll_core(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async { core_client::ensure() }).await;
            if this.update(cx, |_, cx| Self::watch_services(cx)).is_err() {
                return;
            }
            let cards = cx.background_executor().spawn(async { core_client::cards() }).await;
            if this.update(cx, |w, cx| w.set_cards(cards, cx)).is_err() {
                return;
            }
            loop {
                let (states, prs, fm) = cx
                    .background_executor()
                    .spawn(async { (core_client::worktrees(), core_client::prs(), core_client::first_mate()) })
                    .await;
                let alive = this
                    .update(cx, |w, cx| {
                        if w.core != states || w.prs != prs || w.first_mate != fm {
                            w.core = states;
                            w.prs = prs;
                            w.first_mate = fm;
                            w.sync_first_mate_placeholder(cx);
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    /// Keep seahelm-core and seahelm-gateway running after the start's
    /// `ensure` (`watchdog`): ping both every 5 s, off the UI thread, and
    /// `ensure` a silent one again at most every 15 s.
    fn watch_services(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let start = Instant::now();
            let (mut core, mut gateway) = (watchdog::Watch::default(), watchdog::Watch::default());
            core.ensured(start);
            gateway.ensured(start);
            loop {
                cx.background_executor().timer(watchdog::PING_EVERY).await;
                let (core_up, gateway_up) = cx
                    .background_executor()
                    .spawn(async {
                        (
                            core_client::answers(&core_client::socket(), "core.ping"),
                            core_client::answers(&crate::platform::gateway_socket(), "gateway.ping"),
                        )
                    })
                    .await;
                let now = Instant::now();
                // `ensure` waits for the service to come up: on a thread of
                // its own, so the pings go on meanwhile.
                if core.ping(core_up, now) {
                    eprintln!("seahelm-gpui: seahelm-core is not answering; ensure");
                    std::thread::spawn(core_client::ensure_core);
                }
                if gateway.ping(gateway_up, now) {
                    eprintln!("seahelm-gpui: seahelm-gateway is not answering; ensure");
                    std::thread::spawn(core_client::ensure_gateway);
                }
                let gateway_silent = gateway.warn(now);
                let alive = this.update(cx, |w, cx| {
                    if w.gateway_silent != gateway_silent {
                        w.gateway_silent = gateway_silent;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The core's events as they happen: a status change refreshes the rows
    /// at once rather than at the next poll, and a notice is shown as a
    /// banner. Both are logged for comparing with the macOS app.
    fn listen_core(cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        core_client::subscribe(&["pane.status_changed", "pane.notice", "cards.changed", "pane.presence"], tx);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(ev) = rx.next().await {
                let kind = ev.get("type").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
                let get = |k: &str| ev.get(k).cloned().unwrap_or_default();
                match kind.as_str() {
                    // A core that restarted knows none of our panes and has
                    // its cards afresh: register them all again and reload.
                    core_client::CONNECTED => {
                        let Ok((regs, paths, layouts)) = this.update(cx, |w, _| {
                            let paths: Vec<String> = w
                                .fleet
                                .groups
                                .iter()
                                .flat_map(|g| g.items.iter().map(|i| i.worktree_path.clone()))
                                .collect();
                            (w.registrations(), paths, w.core_layouts())
                        }) else {
                            break;
                        };
                        let cards = cx
                            .background_executor()
                            .spawn(async move {
                                for reg in regs {
                                    if let Err(e) = core_client::call("pane.register", reg) {
                                        eprintln!("seahelm-gpui: core pane.register: {e}");
                                    }
                                }
                                if !paths.is_empty() {
                                    core_client::set_worktrees(&paths);
                                }
                                core_client::set_layouts(layouts);
                                core_client::cards()
                            })
                            .await;
                        if this.update(cx, |w, cx| w.set_cards(cards, cx)).is_err() {
                            break;
                        }
                    }
                    "pane.presence" => {
                        if this.update(cx, |w, cx| w.note_presence(&ev, cx)).is_err() {
                            break;
                        }
                    }
                    "cards.changed" => {
                        let cards = core_client::parse_cards(&ev);
                        if this.update(cx, |w, cx| w.set_cards(cards, cx)).is_err() {
                            break;
                        }
                    }
                    "pane.notice" => {
                        let shown = notify::text(&ev);
                        notify::log(
                            "notice",
                            serde_json::json!({"pane": get("pane_session_key"), "worktree": get("worktree_path"),
                                "status": get("new_status"), "shown": shown.is_some()}),
                        );
                        if let Some((title, body)) = shown {
                            let target = notify::target(&ev);
                            cx.background_executor().spawn(async move { notify::deliver(&title, &body, Some(&target)) }).detach();
                        }
                    }
                    _ => {
                        notify::log(
                            "status",
                            serde_json::json!({"pane": get("pane_session_key"), "worktree": get("worktree_path"),
                                "from": get("old_status"), "to": get("status")}),
                        );
                        let states = cx.background_executor().spawn(async { core_client::worktrees() }).await;
                        let alive = this
                            .update(cx, |w, cx| {
                                if w.core != states {
                                    w.core = states;
                                    cx.notify();
                                }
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

    /// Usage, off the main thread: every 45 s, sooner while the core has
    /// nothing yet (it reads both providers just after it starts).
    fn poll_usage(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let usage = cx.background_executor().spawn(async { core_client::usage() }).await;
            let empty = usage.is_empty();
            let alive = this
                .update(cx, |w, cx| {
                    if w.usage != usage {
                        w.usage = usage;
                        cx.notify();
                    }
                })
                .is_ok();
            if !alive {
                break;
            }
            if !empty {
                cx.background_executor().timer(Duration::from_secs(40)).await;
            }
        })
        .detach();
    }

    /// What is on screen, for the core's unseen-completion and banner
    /// decisions: the selected worktree, and whether the window is the
    /// active one.
    /// A new card list. A card that is fresh (new, or asking something new)
    /// and not on screen gets a banner pointing at it; the core holds back
    /// its "needs you" notice while a card shows the question. Answering
    /// happens in the window, never in the banner.
    fn set_cards(&mut self, cards: Vec<core_client::Card>, cx: &mut Context<Self>) {
        let shown = self.selected_worktree();
        let mut announced = HashMap::new();
        for c in &cards {
            let last = self.cards_announced.get(&c.id).copied();
            let on_screen = self.window_active && shown.as_deref() == Some(c.worktree_path.as_str());
            if last.is_none_or(|t| c.fresh_at > t) {
                notify::log("card", serde_json::json!({"id": c.id, "kind": c.kind, "worktree": c.worktree_path, "on_screen": on_screen}));
                // The first list is what was already waiting at launch: shown,
                // not announced.
                if !on_screen && self.cards_loaded {
                    let title = format!("{} asks", short_name(&c.worktree_path));
                    let body = c.message.split_whitespace().collect::<Vec<_>>().join(" ");
                    let target = notify::FocusTarget {
                        worktree_path: c.worktree_path.clone(),
                        pane_session_key: c.pane_session_key.clone(),
                    };
                    cx.background_executor().spawn(async move { notify::deliver(&title, &body, Some(&target)) }).detach();
                }
            }
            announced.insert(c.id.clone(), c.fresh_at);
        }
        self.cards_announced = announced;
        self.cards_loaded = true;
        self.card_submits.retain(|id, _| cards.iter().any(|c| &c.id == id));
        if self.cards != cards {
            self.cards = cards;
            self.sync_inline_suggestions(cx);
            cx.notify();
        }
    }

    fn suggestion_for_pane(&self, session_key: &str) -> Option<crate::terminal_view::InlineSuggestion> {
        let card = self
            .cards
            .iter()
            .filter(|c| c.kind == "suggestion" && c.pane_session_key == session_key)
            .max_by(|a, b| a.created_at.total_cmp(&b.created_at))?;
        let options = if !card.labels.is_empty() {
            card.labels.clone()
        } else {
            card.options.clone()
        };
        if options.is_empty() {
            return None;
        }
        Some(crate::terminal_view::InlineSuggestion {
            card_id: card.id.clone(),
            options,
        })
    }

    fn sync_inline_suggestions(&self, cx: &mut Context<Self>) {
        for (id, panes) in &self.panes {
            for (leaf, view) in &panes.views {
                let wanted = self.suggestion_for_pane(&pane_session(id, *leaf));
                view.update(cx, |v, cx| v.set_suggestion(wanted, cx));
            }
        }
    }

    fn selected_worktree(&self) -> Option<String> {
        self.selected.as_deref().and_then(|id| self.fleet.find(id)).map(|i| i.worktree_path.clone())
    }

    /// The worktree context for the Files sidebar and right-hand Browser:
    /// `~/.config/seahelm/first-mate` while First Mate's full conversation page
    /// is open, otherwise the selected worktree.
    pub(super) fn active_context_worktree(&self) -> Option<String> {
        if self.first_mate_panel.full_page {
            Some(first_mate_chat::ensure_first_mate_dir())
        } else {
            self.selected_worktree()
        }
    }

    fn answer_card(&mut self, id: String, index: usize, cx: &mut Context<Self>) {
        notify::log("card.answer", serde_json::json!({"id": id, "index": index}));
        self.submit_card(id.clone(), cx, move || core_client::answer_card(&id, index));
    }

    fn submit_card(&mut self, id: String, cx: &mut Context<Self>, run: impl FnOnce() -> Result<(), String> + Send + 'static) {
        if matches!(self.card_submits.get(&id), Some(Submit::Sending)) {
            return;
        }
        self.card_submits.insert(id.clone(), Submit::Sending);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { run() }).await;
            let _ = this.update(cx, |w, cx| {
                match result {
                    // A card that stays (a multi-select tick) is ready again.
                    Ok(()) => {
                        w.card_submits.remove(&id);
                    }
                    Err(e) => {
                        eprintln!("seahelm-gpui: card {id}: {e}");
                        w.card_submits.insert(id, Submit::Failed(failure_text(&e)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A card's button took the click; typing goes back to the active surface
    /// (First Mate composer when full-window chat is open, else the terminal).
    fn refocus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_mate_panel.full_page {
            let focus = self.first_mate_panel.composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            return;
        }
        if let Some(id) = self.selected.clone() {
            self.focus_focused(&id, window, cx);
        }
    }

    fn dismiss_card(&mut self, id: String, cx: &mut Context<Self>) {
        notify::log("card.dismiss", serde_json::json!({"id": id}));
        self.submit_card(id.clone(), cx, move || core_client::dismiss_card(&id));
    }

    /// The gear opens Settings over the main area (on the page last shown), or
    /// closes it.
    fn toggle_settings(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.settings_open;
        self.set_settings_open(open, window, cx);
    }

    /// Settings, on `section`.
    fn open_settings(&mut self, section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_section = section;
        self.set_settings_open(true, window, cx);
    }

    fn set_settings_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = open;
        notify::log(if open { "settings.open" } else { "settings.close" }, serde_json::json!({"page": self.settings_section.title()}));
        if open {
            if !self.first_mate_panel.pinned {
                self.first_mate_panel.open = false;
            }
            self.settings_page.update(cx, |p, cx| {
                p.reload(cx);
                cx.notify();
            });
            self.show_settings_section(self.settings_section, cx);
        } else {
            self.set_gateway_open(false, cx);
            self.refocus_terminal(window, cx);
        }
        cx.notify();
    }

    /// A page from the Settings column: seahelm-core's pages are drawn by
    /// `settings_page`, Telegram and Pairing by `gateway_page`, which polls the
    /// gateway only while one of them is on screen.
    fn show_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.settings_section = section;
        if section.is_gateway() {
            self.gateway_page.update(cx, |p, cx| p.set_section(section, cx));
        } else {
            self.settings_page.update(cx, |p, cx| p.set_section(section, cx));
        }
        self.set_gateway_open(self.settings_open && section.is_gateway(), cx);
        cx.notify();
    }

    /// The Settings column, then the page: the macOS app's Settings window,
    /// in the main area.
    fn settings_body(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let nav = SettingsSection::ALL.iter().fold(
            div()
                .w(px(200.))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(10.))
                .py(px(14.))
                .bg(tokens::sidebar_tint())
                .border_r_1()
                .border_color(tokens::hairline())
                .font_family(SYSTEM),
            |nav, &section| {
                let on = section == self.settings_section;
                nav.child(
                    div()
                        .id(SharedString::from(format!("settings-nav-{}", section.title())))
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(9.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(tokens::row_selected()))
                        .when(!on, |d| d.hover(|s| s.bg(tokens::row_hover())))
                        .child(glyph(section.icon(), 12., if on { tokens::accent() } else { tokens::ink_dim() }))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(if on { tokens::ink() } else { tokens::ink_dim() })
                                .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                                .child(section.title()),
                        )
                        .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.show_settings_section(section, cx))),
                )
            },
        );
        let page = if self.settings_section.is_gateway() {
            div().flex_1().min_w_0().min_h_0().flex().child(self.gateway_page.clone())
        } else {
            div().flex_1().min_w_0().min_h_0().flex().child(self.settings_page.clone())
        };
        div().flex_1().min_h_0().flex().flex_row().child(nav).child(page).into_any_element()
    }

    /// The header's folder and clock buttons: open Files or Schedules in the
    /// left column, or return to the fleet if that one is already up.
    fn toggle_side(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        let next = if self.side_tab == Some(tab) { None } else { Some(tab) };
        notify::log("side_panel", serde_json::json!({"tab": format!("{next:?}")}));
        self.set_side(next, cx);
    }

    /// The header's fleet button: put the worktree list back in the left column.
    fn show_fleet(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.side_tab.is_some() {
            notify::log("side_panel", serde_json::json!({"tab": "None"}));
            self.set_side(None, cx);
        }
    }

    fn set_side(&mut self, tab: Option<SideTab>, cx: &mut Context<Self>) {
        self.side_tab = tab;
        let wt = self.active_context_worktree();
        self.side_panel.update(cx, |p, cx| match tab {
            Some(SideTab::Files) => p.show(wt, cx),
            _ => p.hide(cx),
        });
        self.schedules_panel.update(cx, |p, cx| match tab {
            Some(SideTab::Schedules) => p.show(cx),
            _ => p.hide(cx),
        });
        cx.notify();
    }

    /// A schedule's "Open": select its worktree, read the fleet again first
    /// when it is not listed yet (the core made it a moment ago).
    fn open_worktree(&mut self, path: String, cx: &mut Context<Self>) {
        notify::log("schedules.open", serde_json::json!({"worktree": path}));
        let found = move |w: &Self| w.fleet.groups.iter().flat_map(|g| g.items.iter()).find(|i| i.worktree_path == path).map(|i| i.id.clone());
        if let Some(id) = found(self) {
            self.select_from_panel(id, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let snap = cx.background_executor().spawn(async { fleet::read() }).await;
            let _ = this.update(cx, |w, cx| {
                w.fleet = snap;
                if let Some(id) = found(w) {
                    w.select_from_panel(id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `select`, for a caller without the window: focus follows at the
    /// next render (`needs_focus`).
    fn select_from_panel(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.first_mate_panel.pinned {
            self.first_mate_panel.open = false;
        }
        let left_first_mate = self.first_mate_panel.full_page;
        self.first_mate_panel.full_page = false;
        self.set_gateway_open(false, cx);
        self.settings_open = false;
        if left_first_mate || self.selected.as_deref() != Some(id.as_str()) {
            self.browser_drawer_open = false;
            self.browser_maximized = false;
        }
        self.selected = Some(id);
        self.close_drawer();
        self.needs_focus = true;
        self.side_follow(cx);
        cx.notify();
    }

    /// The panel follows the active context (First Mate docs dir or selected worktree).
    fn side_follow(&mut self, cx: &mut Context<Self>) {
        let wt = self.active_context_worktree();
        self.side_panel.update(cx, |p, cx| p.set_worktree(wt, cx));
    }

    fn set_gateway_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.gateway_open != open {
            self.gateway_open = open;
            self.gateway_page.update(cx, |p, cx| p.set_visible(open, cx));
        }
    }

    /// The dock's two words about First Mate, and their colour.
    pub(super) fn first_mate_status(&self) -> (String, Rgba) {
        match &self.first_mate {
            None => ("Core offline".into(), tokens::ink_faint()),
            Some(f) if !f.enabled && f.session_live => ("In the macOS app".into(), tokens::ink_dim()),
            Some(f) if !f.enabled => ("Off".into(), tokens::ink_faint()),
            Some(f) => match f.activity.as_str() {
                "thinking" => ("Working".into(), tokens::running()),
                "needs you" => ("Needs you".into(), tokens::attention()),
                "paused" => ("Paused".into(), tokens::ink_faint()),
                "starting" => ("Starting".into(), tokens::ink_dim()),
                _ => ("Watching".into(), tokens::waiting()),
            },
        }
    }

    /// Keys or the mouse in this window: the user is here. Times First
    /// Mate's daily brief in the core.
    fn note_activity(&mut self) {
        if self.activity_reported.is_some_and(|t| t.elapsed() < ACTIVITY_EVERY) {
            return;
        }
        self.activity_reported = Some(Instant::now());
        std::thread::spawn(|| {
            let _ = core_client::call("client.activity", serde_json::json!({"client": "gpui"}));
        });
    }

    fn report_visible(&self, active: bool, cx: &mut Context<Self>) {
        let path = self.selected.as_deref().and_then(|id| self.fleet.find(id)).map(|i| i.worktree_path.clone());
        cx.background_executor()
            .spawn(async move {
                let worktrees: Vec<String> = path.into_iter().collect();
                let _ = core_client::call("client.visible", serde_json::json!({"client": "gpui", "worktrees": worktrees, "app_active": active}));
            })
            .detach();
    }

    /// Diff stats for every worktree, every fifteen seconds.
    fn poll_git(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let paths: Vec<String> = this
                .read_with(cx, |w, _| {
                    w.fleet.groups.iter().flat_map(|g| g.items.iter().map(|i| i.worktree_path.clone())).collect()
                })
                .unwrap_or_default();
            let stats = cx
                .background_executor()
                .spawn(async move { paths.into_iter().filter_map(|p| fleet::git_stats(&p).map(|s| (p, s))).collect() })
                .await;
            if this
                .update(cx, |w, cx| {
                    if w.git != stats {
                        w.git = stats;
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            let wait = if this.read_with(cx, |w, _| w.git.is_empty()).unwrap_or(true) { 1 } else { 15 };
            cx.background_executor().timer(Duration::from_secs(wait)).await;
        })
        .detach();
    }

    /// The header's memory readout: the focused session's process tree.
    fn poll_memory(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let name = this.read_with(cx, |w, _| w.focused_session()).ok().flatten();
            let bytes = match name {
                Some(n) => cx.background_executor().spawn(async move { session::memory(&n) }).await,
                None => None,
            };
            if this
                .update(cx, |w, cx| {
                    if w.memory != bytes {
                        w.memory = bytes;
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(3)).await;
        })
        .detach();
    }

    /// Listen for external focus requests (e.g. clicking a Windows toast
    /// notification registered under `seahelm://focus?...`) and immediately
    /// raise the window and jump to the requested worktree/pane.
    fn listen_focus(window: &mut Window, cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        notify::listen_focus(tx);
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt;
            while let Some(target) = rx.next().await {
                if this.update_in(cx, |w, window, cx| w.focus_notification(target, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn focus_notification(&mut self, target: notify::FocusTarget, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        cx.activate(true);
        if target.is_empty() {
            return;
        }
        if !self.apply_focus_target(&target, window, cx) && self.fleet.worktree_count() == 0 {
            self.pending_focus = Some(target);
        }
    }

    fn apply_focus_target(&mut self, target: &notify::FocusTarget, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((worktree_id, leaf)) = resolve_focus_target(&self.fleet, &self.panes, target) else {
            return false;
        };
        // Reveal the terminal area if a fullscreen Browser or another zoomed
        // pane was covering the target.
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
        notify::log(
            "notice.focus",
            serde_json::json!({"worktree": worktree_id, "pane": target.pane_session_key, "leaf": leaf}),
        );
        self.pending_focus = None;
        true
    }

    fn select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.first_mate_panel.pinned {
            self.first_mate_panel.open = false;
        }
        let left_first_mate = self.first_mate_panel.full_page;
        self.first_mate_panel.full_page = false;
        self.set_gateway_open(false, cx);
        self.settings_open = false;
        if left_first_mate || self.selected.as_deref() != Some(id.as_str()) {
            self.browser_drawer_open = false;
            self.browser_maximized = false;
        }
        self.selected = Some(id.clone());
        self.close_drawer();
        // Filling the window, the Browser keeps the keyboard: the terminal
        // it would go to is out of sight.
        if self.browser_fills() {
            self.browser_wants_focus = true;
        }
        self.side_follow(cx);
        // On screen in a frontmost window: a turn that ends here is seen.
        self.report_visible(window.is_window_active(), cx);
        notify::log("select", serde_json::json!({"worktree": id}));
        self.focus_focused(&id, window, cx);
        cx.notify();
    }

    /// The session the focused pane of the selected worktree is on.
    fn focused_session(&self) -> Option<String> {
        let id = self.selected.as_deref()?;
        let leaf = self.panes.get(id).map_or(0, |p| p.tree.focused);
        Some(pane_session(id, leaf))
    }

    /// Focus the worktree's focused pane, its terminal made on first use.
    /// False when there is nothing to focus (an asleep pane).
    fn focus_focused(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let leaf = self.panes.entry(id.to_string()).or_default().tree.focused;
        self.focus_leaf(id, leaf, window, cx)
    }

    /// Focus one pane's terminal.
    fn focus_leaf(&mut self, id: &str, leaf: LeafId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.view_for(id, leaf, window, cx) {
            Some(v) => {
                window.focus(&v.focus_handle(cx), cx);
                true
            }
            None => false,
        }
    }

    /// Every pane with a terminal, as `pane.register` takes it.
    fn registrations(&self) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        for (id, pane) in &self.panes {
            let Some(item) = self.fleet.find(id) else { continue };
            for leaf in pane.views.keys() {
                out.push(registration(&pane_session(id, *leaf), item));
            }
        }
        out
    }

    /// One pane's terminal: its session started in the worktree on first
    /// use and registered with seahelm-core; focusing it (a click) makes it
    /// the tree's focused pane.
    fn view_for(&mut self, id: &str, leaf: LeafId, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        if let Some(t) = self.panes.get(id).and_then(|p| p.views.get(&leaf)) {
            return Some(t.clone());
        }
        if self.panes.get(id).is_some_and(|p| p.asleep.contains(&leaf)) {
            return None;
        }
        let item = self.fleet.find(id)?.clone();
        let name = pane_session(id, leaf);
        let cwd = item.worktree_path.clone();
        let reg = registration(&name, &item);
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = core_client::call("pane.register", reg) {
                    eprintln!("seahelm-gpui: core pane.register: {e}");
                }
            })
            .detach();
        let initial_suggestion = self.suggestion_for_pane(&name);
        let view = cx.new(|cx| {
            let mut v = TerminalView::new_in(name, Some(cwd), cx);
            v.font_size = px(crate::fonts::terminal_size());
            if initial_suggestion.is_some() {
                v.set_suggestion(initial_suggestion, cx);
            }
            v
        });
        let handle = view.focus_handle(cx);
        let worktree = id.to_string();
        let sub = cx.on_focus(&handle, window, move |w, _, cx| {
            if let Some(p) = w.panes.get_mut(&worktree) {
                if p.tree.focused != leaf && p.tree.leaves().contains(&leaf) {
                    p.tree.focused = leaf;
                    w.save_layouts();
                    cx.notify();
                }
            }
        });
        let worktree = id.to_string();
        let menu = cx.subscribe(&view, move |w, _, e: &crate::terminal_view::ContextMenuRequested, cx| {
            w.open_pane_menu(worktree.clone(), leaf, e, cx)
        });
        let picked = cx.subscribe(&view, move |w, _, e: &crate::terminal_view::SuggestionPicked, cx| {
            w.answer_card(e.card_id.clone(), e.index, cx);
        });
        let panes = self.panes.entry(id.to_string()).or_default();
        panes.views.insert(leaf, view.clone());
        panes._subscriptions.push(sub);
        panes._subscriptions.push(menu);
        panes._subscriptions.push(picked);
        Some(view)
    }

    fn save_layouts(&self) {
        let layouts: HashMap<&String, SplitTree> = self.panes.iter().filter_map(|(id, p)| Some((id, p.saved_tree()?))).collect();
        if let Ok(text) = serde_json::to_string(&layouts) {
            let _ = std::fs::create_dir_all(platform::config_dir());
            let _ = std::fs::write(layout_file(), text);
        }
        // Every change goes to the core at once too; the fleet poll sends
        // it again every two seconds.
        let layouts = self.core_layouts();
        std::thread::spawn(move || core_client::set_layouts(layouts));
    }

    /// Every worktree this window has terminals open in, its split tree as
    /// seahelm-core keeps desktop layouts (`layouts.set`), by worktree path:
    /// seahelm-web lays the worktree's panes out the same way. Asleep panes
    /// stay in (their sessions run on).
    fn core_layouts(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut out = serde_json::Map::new();
        for (id, p) in &self.panes {
            if p.views.is_empty() {
                continue;
            }
            let Some(item) = self.fleet.find(id) else { continue };
            out.insert(item.worktree_path.clone(), p.tree.to_core(&|leaf| pane_session(id, leaf)));
        }
        out
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let leaf = self.panes.entry(id.clone()).or_default().tree.split(axis);
        notify::log("split", serde_json::json!({"worktree": id, "axis": format!("{axis:?}")}));
        self.save_layouts();
        if let Some(v) = self.view_for(&id, leaf, window, cx) {
            window.focus(&v.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Close the focused pane: its session ends with it (the app's cmd+w on
    /// a split). The last pane of a worktree stays.
    fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘W with the keyboard in the Browser closes its tab on screen.
        if self.close_focused_browser_tab(window, cx) {
            return;
        }
        let Some(id) = self.selected.clone() else { return };
        let Some(panes) = self.panes.get_mut(&id) else { return };
        let leaf = panes.tree.focused;
        // The last pane stays.
        if panes.tree.len() <= 1 || !panes.tree.remove(leaf) {
            return;
        }
        panes.views.remove(&leaf);
        notify::log("close_pane", serde_json::json!({"worktree": id, "leaf": leaf}));
        let name = pane_session(&id, leaf);
        cx.background_executor()
            .spawn(async move {
                let _ = core_client::call("pane.unregister", serde_json::json!({"pane": name}));
                let _ = crate::platform::command(session::daemon_binary()).args(["kill", &name]).output();
            })
            .detach();
        self.save_layouts();
        self.focus_focused(&id, window, cx);
        cx.notify();
    }

    fn focus_pane(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        if self.wants_compact_pane_tabs(&id) {
            // Beside the Browser the tabs run left to right only, as on macOS.
            if self.browser_docked() && matches!(dir, Direction::Up | Direction::Down) {
                return;
            }
            let forward = matches!(dir, Direction::Right | Direction::Down);
            self.cycle_pane_tab(forward, window, cx);
            return;
        }
        let Some(next) = self.panes.get(&id).and_then(|p| p.tree.neighbour(dir)) else { return };
        if let Some(p) = self.panes.get_mut(&id) {
            p.tree.focused = next;
        }
        self.save_layouts();
        self.focus_leaf(&id, next, window, cx);
        cx.notify();
    }

    /// The terminal body's place in the window: right of the fleet column,
    /// under the header.
    /// The panes' body in window coordinates: as last laid out (it sits under
    /// the header and whatever strips are up), else estimated from the window.
    fn body_bounds(&self, window: &Window) -> (f32, f32, f32, f32) {
        if let Some(b) = self.body_rect.get() {
            return (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width).max(1.0),
                f32::from(b.size.height).max(1.0),
            );
        }
        let size = window.viewport_size();
        let x = if self.sidebar_docked() { self.sidebar_width } else { 0.0 };
        (x, HEADER_H, (f32::from(size.width) - x).max(1.0), (f32::from(size.height) - HEADER_H).max(1.0))
    }

    /// The selected worktree's panes, laid out from the tree's frames, with
    /// their dividers and, when there are several, a wash over all but the
    /// focused one.
    fn panes_body(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tree = self.panes.entry(id.to_string()).or_default().tree.clone();
        let zoomed = self.display_zoomed_leaf(id);
        let several = tree.len() > 1 && zoomed.is_none();
        // Panes are placed as fractions of the body, not px from the window:
        // the card and pane-tab strips above it change its height,
        // and px sizes made from the window ran the bottom rows off screen.
        let measured = self.body_rect.clone();
        let mut body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .bg(theme::rgb(theme::bg()))
            .child(
                gpui::canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| ())
                    .absolute()
                    .size_full(),
            );
        let frames: Vec<(LeafId, Rect)> = match zoomed {
            Some(leaf) => vec![(leaf, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 })],
            None => tree.frames(),
        };
        for (leaf, r) in frames {
            if self.panes.get(id).is_some_and(|p| p.asleep.contains(&leaf)) {
                let worktree = id.to_string();
                body = body.child(
                    div()
                        .absolute()
                        .left(relative(r.x))
                        .top(relative(r.y))
                        .w(relative(r.w))
                        .h(relative(r.h))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .font_family(SYSTEM)
                        .text_size(px(12.))
                        .text_color(tokens::ink_dim())
                        .child("Pane asleep · its session keeps running")
                        .child(
                            div()
                                .id(SharedString::from(format!("wake-{id}-{leaf}")))
                                .px(px(12.))
                                .h(px(26.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .border_1()
                                .border_color(tokens::hairline())
                                .text_color(tokens::ink())
                                .cursor_pointer()
                                .hover(|s| s.bg(tokens::row_hover()))
                                .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.wake_pane(&worktree, leaf, window, cx)))
                                .child("Wake"),
                        ),
                );
                continue;
            }
            let Some(view) = self.view_for(id, leaf, window, cx) else { continue };
            let mut pane = div()
                .absolute()
                .left(relative(r.x))
                .top(relative(r.y))
                .w(relative(r.w))
                .h(relative(r.h))
                .child(view);
            if several && leaf != tree.focused {
                pane = pane.child(div().absolute().inset_0().bg(tokens::inactive_wash()));
            }
            if let Some(corner) = self.pane_corner(id, leaf, cx) {
                pane = pane.child(corner);
            }
            body = body.child(pane);
        }
        for d in tree.dividers().into_iter().filter(|_| zoomed.is_none()) {
            let worktree = id.to_string();
            let path = d.path.clone();
            let path2 = d.path.clone();
            let (axis, area) = (d.axis, d.area);
            let line = div().bg(tokens::hairline());
            let strip = match d.axis {
                Axis::Horizontal => div()
                    .absolute()
                    .left(relative(d.at))
                    .ml(px(-DIVIDER_HIT / 2.))
                    .top(relative(d.area.y))
                    .w(px(DIVIDER_HIT))
                    .h(relative(d.area.h))
                    .flex()
                    .justify_center()
                    .cursor_col_resize()
                    .child(line.w(px(1.)).h_full()),
                Axis::Vertical => div()
                    .absolute()
                    .top(relative(d.at))
                    .mt(px(-DIVIDER_HIT / 2.))
                    .left(relative(d.area.x))
                    .h(px(DIVIDER_HIT))
                    .w(relative(d.area.w))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .cursor_row_resize()
                    .child(line.h(px(1.)).w_full()),
            };
            let dragging = self.split_drag.as_ref().is_some_and(|s| s.worktree == id && s.path == d.path);
            body = body.child(
                strip
                    .id(SharedString::from(format!("split-{id}-{:?}", d.path)))
                    .occlude()
                    .when(dragging, |s| s.bg(tokens::alpha(tokens::accent(), 0.10)))
                    .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.10)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |w, _: &MouseDownEvent, _, cx| {
                            w.split_drag = Some(SplitDrag { worktree: worktree.clone(), path: path.clone(), axis, area });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |w, e: &ClickEvent, _, cx| {
                        if e.click_count() == 2 {
                            if let Some(id) = w.selected.clone() {
                                if let Some(p) = w.panes.get_mut(&id) {
                                    p.tree.equalize(&path2);
                                }
                                w.save_layouts();
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        body.into_any_element()
    }

    fn refresh_pane_themes(&self, cx: &mut Context<Self>) {
        for panes in self.panes.values() {
            for view in panes.views.values() {
                view.update(cx, |v, cx| v.refresh_theme(cx));
            }
        }
    }

    /// Dark ↔ light: View ▸ Toggle Light/Dark.
    fn flip_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if theme::is_dark() { theme::ThemeMode::Light } else { theme::ThemeMode::Dark };
        theme::apply_mode(mode, theme::appearance_is_dark(cx.window_appearance()));
        crate::user_config::set_later("theme_mode", serde_json::json!(mode.as_str()));
        notify::log("theme", serde_json::json!({"mode": mode.as_str(), "dark": theme::is_dark()}));
        self.settings_page.update(cx, |p, cx| p.sync_theme_mode(mode, cx));
        self.refresh_pane_themes(cx);
        window.refresh();
        cx.notify();
    }

    /// The group button: repository → status → activity.
    fn cycle_grouping(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.grouping = self.grouping.next();
        cx.notify();
    }

    /// The fleet as the column shows it: seahelm-core's verdict laid over
    /// every worktree it watches, then grouped.
    fn display_groups(&self, now: f64) -> Vec<Group> {
        let mut groups = self.fleet.groups.clone();
        for item in groups.iter_mut().flat_map(|g| g.items.iter_mut()) {
            if let Some(c) = self.core.get(&item.worktree_path) {
                if let Some(title) = &c.title {
                    item.title = title.clone();
                }
                item.status = c.status.clone();
                item.unseen = c.unseen;
                item.running_since = c.running_since;
                item.last_activity_at = c.last_activity_at;
            }
        }
        fleet::regroup(&groups, self.grouping, now)
    }

    /// The folder button: pick a directory and add it as a project.
    fn add_project(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pick_project(cx);
    }

    /// The folder picker: the fleet's folder button and File ▸ Add Project.
    fn pick_project(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add Project".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().map(|p| p.to_string_lossy().into_owned()) else { return };
            if let Err(e) = fleet::add_project(&path) {
                eprintln!("seahelm-gpui: add project: {e}");
                return;
            }
            let snap = cx.background_executor().spawn(async { fleet::read() }).await;
            let _ = this.update(cx, |w, cx| {
                w.fleet = snap;
                cx.notify();
            });
        })
        .detach();
    }

    fn on_divider_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.dragging_divider = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &self.split_drag {
            let (x0, y0, w, h) = self.body_bounds(window);
            let ratio = match drag.axis {
                Axis::Horizontal => (f32::from(e.position.x) - x0 - drag.area.x * w) / (drag.area.w * w).max(1.0),
                Axis::Vertical => (f32::from(e.position.y) - y0 - drag.area.y * h) / (drag.area.h * h).max(1.0),
            };
            let (id, path) = (drag.worktree.clone(), drag.path.clone());
            if let Some(p) = self.panes.get_mut(&id) {
                p.tree.set_ratio(&path, ratio);
            }
            cx.notify();
            return;
        }
        if self.dragging_browser {
            self.drag_browser_divider(f32::from(e.position.x), window);
            cx.notify();
            return;
        }
        if self.dragging_divider {
            let max = (f32::from(window.viewport_size().width) * 0.5).max(SIDEBAR_MIN);
            self.sidebar_width = f32::from(e.position.x).clamp(SIDEBAR_MIN, max);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.split_drag.take().is_some() {
            self.save_layouts();
            cx.notify();
        }
        if self.dragging_divider {
            self.dragging_divider = false;
            cx.notify();
        }
        if self.dragging_browser {
            self.dragging_browser = false;
            self.end_browser_drag();
            cx.notify();
        }
    }

    /// Detach a pane's terminal, its session left running (Sleep Pane).
    fn sleep_pane(&mut self, worktree: &str, leaf: LeafId, cx: &mut Context<Self>) {
        let Some(p) = self.panes.get_mut(worktree) else { return };
        p.views.remove(&leaf);
        p.asleep.insert(leaf);
        notify::log("sleep_pane", serde_json::json!({"worktree": worktree, "leaf": leaf}));
        cx.notify();
    }

    fn wake_pane(&mut self, worktree: &str, leaf: LeafId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.panes.get_mut(worktree) else { return };
        p.asleep.remove(&leaf);
        p.tree.focused = leaf;
        if let Some(v) = self.view_for(worktree, leaf, window, cx) {
            window.focus(&v.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn resize_pane(&mut self, axis: Axis, delta: f32, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        if self.panes.get_mut(&id).is_some_and(|p| p.tree.nudge(axis, delta)) {
            self.save_layouts();
            cx.notify();
        }
    }

    fn equalize_split(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        if self.panes.get_mut(&id).is_some_and(|p| p.tree.equalize_focused()) {
            self.save_layouts();
            cx.notify();
        }
    }

    /// The next (or previous) worktree in the fleet's order, wrapping.
    fn step_worktree(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.display_groups(fleet::now()).into_iter().flat_map(|g| g.items.into_iter().map(|i| i.id)).collect();
        if ids.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|s| ids.iter().position(|i| i == s));
        let next = match at {
            Some(i) => (i as isize + step).rem_euclid(ids.len() as isize) as usize,
            None => 0,
        };
        self.select(ids[next].clone(), window, cx);
    }

    /// The new-worktree sheet for the selected worktree's project (cmd+n).
    fn new_worktree_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self
            .selected
            .as_deref()
            .and_then(|id| self.project_of(id))
            .or_else(|| self.fleet.groups.iter().find(|g| !g.path.is_empty()).map(|g| (g.path.clone(), g.title.clone())));
        if let Some((path, name)) = project {
            self.open_new_worktree(path, name, window, cx);
        }
    }

    fn toggle_sidebar(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.flip_sidebar();
        cx.notify();
    }

    /// ⌘B / the header button. While compact the sidebar is only peeked at, so
    /// the preference stays what the user chose while wide (as on macOS); else
    /// a peek-and-close in a narrow window hid the fleet for good once wide.
    fn flip_sidebar(&mut self) {
        self.sidebar_visible = !self.sidebar_visible;
        if !self.compact_active {
            self.user_sidebar_visible = self.sidebar_visible;
        }
    }

    /// The sidebar as a column beside the terminals (wide windows).
    fn sidebar_docked(&self) -> bool {
        self.sidebar_visible && !self.compact_active
    }

    /// Compact: the sidebar floats over the terminals as a drawer, which keep
    /// their full width (no reflow just to glance at the fleet).
    fn drawer_open(&self) -> bool {
        self.sidebar_visible && self.compact_active
    }

    /// A pick in the drawer (a worktree, a file) slides it shut so the
    /// terminals are uncovered again; the stored preference is untouched.
    fn close_drawer(&mut self) {
        if self.drawer_open() {
            self.sidebar_visible = false;
        }
    }

    /// Apply compact from the window width (edge-triggered sidebar, like AppKit).
    /// Called at the start of `render` so the same frame uses the new mode.
    fn evaluate_compact(&mut self, window: &Window) {
        let width = f32::from(window.viewport_size().width);
        if width <= 0.0 {
            return;
        }
        let next = crate::compact::should_be_active(width, self.compact_active);
        if next == self.compact_active {
            return;
        }
        let entered = next && !self.compact_active;
        let exited = !next && self.compact_active;
        self.compact_active = next;
        if entered && self.sidebar_visible {
            self.sidebar_visible = false;
        } else if exited {
            self.sidebar_visible = self.user_sidebar_visible;
            // The drawer is compact's: it does not come back by itself the
            // next time the window narrows.
            self.browser_drawer_open = false;
        }
        if entered {
            // Compact lays no column out, so nothing to fill the window with.
            self.browser_maximized = false;
        }
    }

    /// The worktree's panes as tabs: in compact, and while the Browser
    /// column is on screen.
    fn wants_compact_pane_tabs(&self, id: &str) -> bool {
        let leaf_count = self.panes.get(id).map(|p| p.tree.len()).unwrap_or(0);
        crate::compact::should_show_pane_tabs(self.compact_active, self.browser_docked(), leaf_count)
    }

    /// Zoom used for layout: compact forces the focused leaf; otherwise manual zoom.
    fn display_zoomed_leaf(&self, id: &str) -> Option<LeafId> {
        if self.wants_compact_pane_tabs(id) {
            return self.panes.get(id).map(|p| p.tree.focused);
        }
        self.zoomed_leaf(id)
    }

    fn select_pane_tab(&mut self, id: &str, leaf: LeafId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.panes.get_mut(id) {
            if !p.tree.leaves().contains(&leaf) {
                return;
            }
            p.tree.focused = leaf;
        }
        self.save_layouts();
        self.focus_leaf(id, leaf, window, cx);
        cx.notify();
    }

    fn cycle_pane_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let Some(panes) = self.panes.get(&id) else { return };
        let leaves = panes.tree.leaves();
        if leaves.len() < 2 {
            return;
        }
        let idx = leaves.iter().position(|l| *l == panes.tree.focused).unwrap_or(0);
        let next = if forward {
            leaves[(idx + 1) % leaves.len()]
        } else {
            leaves[(idx + leaves.len() - 1) % leaves.len()]
        };
        self.select_pane_tab(&id, next, window, cx);
    }

    /// The pane tabs (2+ leaves), drawn in the header row in place of the
    /// title, as the macOS header hoists its pane strip.
    fn compact_pane_strip(&self, id: &str, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.wants_compact_pane_tabs(id) {
            return None;
        }
        let panes = self.panes.get(id)?;
        let leaves = panes.tree.leaves();
        let focused = panes.tree.focused;
        // `.occlude()` lives on the scroll strip (not each tab child) so it
        // blocks `drag_area()` behind the header without blocking this strip's
        // own `should_handle_scroll()` hit test.
        let mut strip = div()
            .id(SharedString::from(format!("compact-pane-strip-{id}")))
            .occlude()
            .w_full()
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .overflow_x_scroll()
            .font_family(SYSTEM)
            .text_size(px(12.));
        for leaf in leaves {
            let title = self.pane_tab_title(id, leaf, cx);
            let row = id.to_string();
            let active = leaf == focused;
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("pane-tab-{id}-{leaf}")))
                    .h(px(24.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .flex_none()
                    .cursor_pointer()
                    .text_color(if active { tokens::ink() } else { tokens::ink_dim() })
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .when(active, |d| d.bg(tokens::row_hover()))
                    .when(!active, |d| d.hover(|s| s.bg(tokens::row_hover())))
                    .child(title)
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                        w.select_pane_tab(&row, leaf, window, cx)
                    })),
            );
        }
        Some(strip.into_any_element())
    }

    /// A pane tab's text, in the macOS app's order (`PaneTitleResolver`): the
    /// user's name for the pane, else the core's title for its agent session,
    /// else — for an agent pane — the title the agent set, else the branch
    /// (what the header shows for the worktree), and only then its `#n`.
    fn pane_tab_title(&self, id: &str, leaf: LeafId, cx: &App) -> String {
        let facts = self.pane_facts.get(&pane_session(id, leaf));
        let named = facts.and_then(|f| f.custom_title.as_deref().or(f.display_title.as_deref())).map(str::trim).filter(|t| !t.is_empty());
        if let Some(t) = named {
            return t.to_string();
        }
        // A shell's own title (user@host, a prompt) says nothing a tab needs.
        let is_agent = facts.is_some_and(|f| !f.agent.is_empty() && !f.agent.eq_ignore_ascii_case("unknown"));
        if is_agent {
            if let Some(t) = self.panes.get(id).and_then(|p| p.views.get(&leaf)).and_then(|v| v.read(cx).title()) {
                return t;
            }
        }
        if let Some(item) = self.fleet.find(id) {
            for t in [&item.branch, &item.title] {
                if !t.trim().is_empty() {
                    return t.trim().to_string();
                }
            }
        }
        match facts.and_then(|f| f.handle) {
            Some(n) => format!("#{n}"),
            None => format!("Pane {leaf}"),
        }
    }
}

/// A pane's session: the worktree's own for its first pane, numbered after
/// it for the panes split from it.
pub fn pane_session(worktree_id: &str, leaf: LeafId) -> String {
    match leaf {
        0 => session_name(worktree_id),
        n => format!("{}-{n}", session_name(worktree_id)),
    }
}

fn layout_file() -> std::path::PathBuf {
    platform::config_dir().join("gpui-layout.json")
}

fn load_layouts() -> HashMap<String, SplitTree> {
    std::fs::read_to_string(layout_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Our own session per worktree, in our own daemon directory: attaching to
/// the app's live sessions would shrink its panes to our window.
pub fn session_name(worktree_id: &str) -> String {
    let base = std::path::Path::new(worktree_id).file_name().and_then(|n| n.to_str()).unwrap_or("worktree");
    let mut h: u32 = 2166136261;
    for b in worktree_id.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
    format!("gpui-{clean}-{h:08x}")
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.evaluate_compact(window);
        let selected = self.selected.clone().filter(|id| self.fleet.find(id).is_some());
        let body = if self.settings_open {
            Some(self.settings_body(cx))
        } else if self.first_mate_panel.full_page {
            Some(self.render_first_mate_full_chat(cx))
        } else {
            selected.as_deref().map(|id| self.panes_body(id, window, cx))
        };
        let pane_tabs = if self.settings_open || self.first_mate_panel.full_page {
            None
        } else {
            selected.as_deref().and_then(|id| self.compact_pane_strip(id, cx))
        };
        if !self.watching_activation {
            self.watching_activation = true;
            cx.observe_window_activation(window, |w, window, cx| {
                let active = window.is_window_active();
                notify::log(if active { "activate" } else { "deactivate" }, serde_json::json!({}));
                w.window_active = active;
                if active {
                    Self::refresh_agents(cx);
                }
                w.report_visible(active, cx);
            })
            .detach();
        }
        if self.fleet.worktree_count() > 0 {
            if let Some(target) = self.pending_focus.take() {
                self.apply_focus_target(&target, window, cx);
            }
        }
        if self.needs_focus && !self.settings_open && !self.first_mate_panel.open {
            if self.first_mate_panel.full_page {
                let focus = self.first_mate_panel.composer.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.needs_focus = false;
            } else if let Some(id) = selected.as_deref() {
                if self.focus_focused(id, window, cx) {
                    self.needs_focus = false;
                }
            }
        }
        // After the terminal's: an item just opened has the last word.
        self.focus_browser_if_asked(window, cx);
        let title: SharedString = match selected.as_deref().and_then(|id| self.fleet.find(id)) {
            _ if self.settings_open => "Settings".into(),
            _ if self.first_mate_panel.full_page => "First Mate".into(),
            Some(item) => item.title.clone().into(),
            None => "Seahelm".into(),
        };
        let width = self.sidebar_width;

        let mut root = div()
            .id("workspace")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .font(crate::fonts::font(MONO))
            .on_action(cx.listener(|w, _: &SplitRight, window, cx| w.split(Axis::Horizontal, window, cx)))
            .on_action(cx.listener(|w, _: &SplitDown, window, cx| w.split(Axis::Vertical, window, cx)))
            .on_action(cx.listener(|w, _: &ClosePane, window, cx| w.close_pane(window, cx)))
            .on_action(cx.listener(|w, _: &FocusPaneLeft, window, cx| w.focus_pane(Direction::Left, window, cx)))
            .on_action(cx.listener(|w, _: &FocusPaneRight, window, cx| w.focus_pane(Direction::Right, window, cx)))
            .on_action(cx.listener(|w, _: &FocusPaneUp, window, cx| w.focus_pane(Direction::Up, window, cx)))
            .on_action(cx.listener(|w, _: &FocusPaneDown, window, cx| w.focus_pane(Direction::Down, window, cx)))
            .on_action(cx.listener(|w, _: &ZoomPane, window, cx| {
                if !w.zoom_browser(window, cx) {
                    w.toggle_zoom(cx)
                }
            }))
            .on_action(cx.listener(|w, _: &ResizePaneLeft, _, cx| w.resize_pane(Axis::Horizontal, -0.05, cx)))
            .on_action(cx.listener(|w, _: &ResizePaneRight, _, cx| w.resize_pane(Axis::Horizontal, 0.05, cx)))
            .on_action(cx.listener(|w, _: &ResizePaneUp, _, cx| w.resize_pane(Axis::Vertical, -0.05, cx)))
            .on_action(cx.listener(|w, _: &ResizePaneDown, _, cx| w.resize_pane(Axis::Vertical, 0.05, cx)))
            .on_action(cx.listener(|w, _: &EqualizeSplit, _, cx| w.equalize_split(cx)))
            .on_action(cx.listener(|w, _: &NextWorktree, window, cx| w.step_worktree(1, window, cx)))
            .on_action(cx.listener(|w, _: &PrevWorktree, window, cx| w.step_worktree(-1, window, cx)))
            .on_action(cx.listener(|w, _: &ToggleSidebar, _, cx| {
                w.flip_sidebar();
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ToggleFirstMate, window, cx| w.toggle_first_mate_chat(window, cx)))
            // The macOS app's cmd+p opens First Mate's floating panel and
            // focuses its composer (never closes it).
            .on_action(cx.listener(|w, _: &CommandPalette, window, cx| {
                w.open_first_mate_panel(None, window, cx);
            }))
            .on_action(cx.listener(|w, _: &NewWorktreeHere, window, cx| w.new_worktree_here(window, cx)))
            .on_action(cx.listener(|w, _: &ToggleBrowser, window, cx| w.toggle_browser(window, cx)))
            .on_action(cx.listener(|w, _: &ToggleSettings, window, cx| {
                let open = !w.settings_open;
                w.set_settings_open(open, window, cx);
            }))
            // The menu bar's window-level items (`app_menu`).
            .on_action(cx.listener(|w, _: &app_menu::PairRemoteClients, window, cx| {
                w.open_settings(SettingsSection::Pairing, window, cx)
            }))
            .on_action(cx.listener(|w, _: &app_menu::AddProject, _, cx| w.pick_project(cx)))
            .on_action(cx.listener(|w, _: &app_menu::ShowFleet, _, cx| w.set_side(None, cx)))
            .on_action(cx.listener(|w, _: &app_menu::ShowFiles, _, cx| w.set_side(Some(SideTab::Files), cx)))
            .on_action(cx.listener(|w, _: &app_menu::ShowSchedules, _, cx| w.set_side(Some(SideTab::Schedules), cx)))
            .on_action(cx.listener(|w, _: &app_menu::ToggleTheme, window, cx| w.flip_theme(window, cx)))
            .on_action(cx.listener(|_, _: &app_menu::Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &app_menu::ZoomWindow, window, _| window.zoom_window()))
            .capture_key_down(cx.listener(|w, _: &KeyDownEvent, _, _| w.note_activity()))
            .capture_any_mouse_down(cx.listener(|w, _: &MouseDownEvent, _, _| w.note_activity()));
        if self.dragging_divider || self.dragging_browser || self.split_drag.as_ref().is_some_and(|d| d.axis == Axis::Horizontal) {
            root = root.cursor_col_resize();
        }

        if self.sidebar_docked() {
            root = root.child(self.sidebar(width, window, cx));
        }
        if self.split_drag.as_ref().is_some_and(|d| d.axis == Axis::Vertical) {
            root = root.cursor_row_resize();
        }
        // While a divider is dragged, follow the pointer window-wide: the
        // dividers occlude what is under them (so a drag never starts a
        // selection), which also hides them from the root's own hover-bound
        // move and up listeners.
        if self.dragging_divider || self.dragging_browser || self.split_drag.is_some() {
            let this = cx.entity();
            root = root.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let on_move = this.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                on_move.update(cx, |w, cx| w.on_mouse_move(e, window, cx));
                            }
                        });
                        let on_up = this.clone();
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                on_up.update(cx, |w, cx| w.on_mouse_up(e, window, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            );
        }
        let viewport = f32::from(window.viewport_size().width);
        if self.browser_fills() {
            // The terminal is left out (its sessions run on); the Browser
            // takes everything right of the fleet.
            let fleet = if self.sidebar_docked() { width } else { 0.0 };
            root = root.child(self.browser_column((viewport - fleet).max(browser::MIN_BROWSER), window.is_maximized(), cx));
        } else {
            root = root.child(self.terminal_column(title, pane_tabs, body, window.is_maximized(), cx));
        }
        if self.browser_docked() && !self.browser_fills() {
            let browser_w = self.browser_column_width(viewport);
            root = root.child(self.browser_column(browser_w, window.is_maximized(), cx));
            root = root.child(self.browser_divider(browser_w, cx));
        }
        if self.sidebar_docked() {
            root = root.child(self.divider(width, cx));
        }
        if self.browser_drawer() {
            let drawer_w = browser::drawer_width(self.browser_width, viewport);
            root = root
                .child(
                    div()
                        .id("browser-drawer-dim")
                        .absolute()
                        .inset_0()
                        .bg(gpui::rgba(0x00000047))
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|w, _: &MouseDownEvent, window, cx| w.toggle_browser(window, cx)),
                        ),
                )
                .child(
                    div()
                        .id("browser-drawer")
                        .absolute()
                        .right_0()
                        .top_0()
                        .h_full()
                        .occlude()
                        .shadow_lg()
                        .child(self.browser_column(drawer_w, window.is_maximized(), cx)),
                );
        }
        if self.drawer_open() {
            let viewport = f32::from(window.viewport_size().width);
            let drawer_w = width.min(viewport * DRAWER_MAX_SHARE).max(SIDEBAR_MIN.min(viewport));
            root = root
                .child(
                    div()
                        .id("drawer-dim")
                        .absolute()
                        .inset_0()
                        .bg(gpui::rgba(0x00000047))
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|w, _: &MouseDownEvent, _, cx| {
                                w.close_drawer();
                                w.needs_focus = true;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("drawer")
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .occlude()
                        .shadow_lg()
                        .child(self.sidebar(drawer_w, window, cx)),
                );
        }
        if let Some(fm_overlay) = self.first_mate_floating_overlay(window, cx) {
            root = root.child(fm_overlay);
        }
        if let Some(overlay) = self.overlays(window, cx) {
            root = root.child(overlay);
        }
        root
    }
}

impl Workspace {
    fn sidebar(&mut self, width: f32, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(tokens::sidebar_tint())
            .child(self.sidebar_header(cx))
            .when(self.side_tab.is_some(), |d| d.child(div().h(px(1.)).w_full().bg(tokens::hairline())))
            .when(self.side_tab == Some(SideTab::Files), |d| d.child(self.side_panel.clone()))
            .when(self.side_tab == Some(SideTab::Schedules), |d| d.child(self.schedules_panel.clone()))
            .when(self.side_tab.is_none(), |d| {
                d.child(self.fleet_header(cx))
                    .child(div().mt(px(11.)).h(px(1.)).w_full().bg(tokens::hairline()))
                    .child(self.fleet_list(cx))
                    .when(platform::MAC, |d| d.child(self.first_mate_dock(cx)))
            })
            .children(self.update_banner(cx))
    }

    /// 40pt: on macOS the traffic lights take the left slot and icons align
    /// right; on Windows/Linux window buttons live on the top-right, so First
    /// Mate sits in the top-left slot.
    fn sidebar_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(HEADER_H))
            .flex_none()
            .relative()
            .child(drag_area())
            .flex()
            .flex_row()
            .items_center()
            .when(platform::MAC, |d| d.justify_end().pr(px(8.)).gap(px(2.)))
            .when(!platform::MAC, |d| {
                d.child(self.first_mate_header_pill(cx))
                    .child(div().flex_1().min_w(px(0.)))
            })
            // Fleet → Files → Schedules → Settings → collapse.
            .child(
                chrome_icon("ship-wheel", self.side_tab.is_none())
                    .id("toggle-fleet")
                    .on_click(cx.listener(Self::show_fleet)),
            )
            .child(
                chrome_icon("folder", self.side_tab == Some(SideTab::Files))
                    .id("toggle-files")
                    .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.toggle_side(SideTab::Files, cx))),
            )
            .child(
                chrome_icon("clock", self.side_tab == Some(SideTab::Schedules))
                    .id("toggle-schedules")
                    .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.toggle_side(SideTab::Schedules, cx))),
            )
            .child(chrome_icon("settings", self.settings_open).id("toggle-settings").on_click(cx.listener(Self::toggle_settings)))
            .child(chrome_icon("panel-left", false).id("toggle-sidebar").on_click(cx.listener(Self::toggle_sidebar)))
    }

    fn fleet_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.fleet.worktree_count();
        let running = self.core.values().filter(|c| c.status == "Running").count();
        let subtitle = if running > 0 { format!("{n} · {running} running") } else { format!("{n}") };
        div()
            .mt(px(13.))
            .px(px(15.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(13.)).line_height(px(17.)).text_color(tokens::accent()).child("◍"))
            .child(div().text_size(px(12.5)).line_height(px(16.)).font_weight(FontWeight::BOLD).text_color(tokens::ink()).child("Fleet"))
            .child(div().text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_faint()).child(subtitle))
            .child(div().flex_1())
            .child(
                div()
                    .id("add-project")
                    .cursor_pointer()
                    .on_click(cx.listener(Self::add_project))
                    .child(glyph("folder-plus", 13., tokens::ink_dim())),
            )
            .child(
                div()
                    .id("grouping")
                    .cursor_pointer()
                    .on_click(cx.listener(Self::cycle_grouping))
                    .child(glyph("group", 13., if self.grouping == Grouping::Repository { tokens::ink_dim() } else { tokens::accent() })),
            )
    }

    fn fleet_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("fleet-list")
            .flex_1()
            .overflow_y_scroll()
            .mt(px(14.))
            .pt(px(2.))
            .pb(px(12.))
            .px(px(15.))
            .flex()
            .flex_col()
            .gap(px(2.));
        if let Some(err) = &self.fleet.error {
            list = list.child(div().text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_faint()).child(err.clone()));
        }
        let now = fleet::now();
        for (gi, group) in self.display_groups(now).iter().enumerate() {
            let project = (!group.path.is_empty()).then(|| (group.path.clone(), group.title.clone()));
            let base_override = (!group.path.is_empty())
                .then(|| crate::user_config::lookup_project_base(&self.project_base_branches, &group.path))
                .flatten();
            list = list.child(group_header(
                &group.title,
                gi == 0,
                group.items.len() >= 3,
                project,
                base_override,
                cx,
            ));
            let mut rows = div().flex().flex_col().gap(px(4.));
            for item in &group.items {
                rows = rows.child(self.row(item, now, cx));
            }
            list = list.child(rows);
        }
        list
    }

    fn row(&self, item: &Item, now: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = !self.first_mate_panel.full_page && self.selected.as_deref() == Some(item.id.as_str());
        let menu_on = self.row_menu.as_ref().is_some_and(|m| m.is_on(&item.id));
        let panes = self.panes.get(&item.id).map_or(0, |p| p.views.len());
        let stats = self.git.get(&item.worktree_path);
        let id = item.id.clone();

        let mut line2 = div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(8.))
            .child(div().text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_dim()).one_line().child(item.subtitle.clone()));
        if let Some(s) = stats.filter(|s| s.added + s.removed + s.ahead + s.behind > 0) {
            let mut g = div().flex().flex_row().text_size(px(10.)).line_height(px(13.));
            if s.added + s.removed > 0 {
                g = g
                    .child(div().text_color(tokens::diff_add()).child(format!("+{}", s.added)))
                    .child(div().text_color(tokens::diff_del()).child(format!(" \u{2212}{}", s.removed)));
            }
            let mut sync = String::new();
            if s.ahead > 0 {
                sync += &format!("↑{}", s.ahead);
            }
            if s.behind > 0 {
                sync += &format!("↓{}", s.behind);
            }
            if !sync.is_empty() {
                g = g.child(div().text_color(tokens::ink_faint()).child(format!("  {sync}")));
            }
            line2 = line2.child(g);
        }
        if let Some(pr) = self.prs.get(&item.worktree_path) {
            line2 = line2.child(pr_badge(pr));
        }
        let waiting = self.cards.iter().filter(|c| c.worktree_path == item.worktree_path).count();
        if waiting > 0 {
            line2 = line2.child(
                div()
                    .flex_none()
                    .px(px(5.))
                    .rounded(px(4.))
                    .bg(tokens::alpha(tokens::waiting(), 0.18))
                    .text_size(px(10.))
                    .line_height(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::waiting())
                    .child(format!("? {waiting}")),
            );
        }
        line2 = line2.child(div().flex_1()).child(
            div()
                .flex_none()
                .text_size(px(10.)).line_height(px(13.))
                .text_color(tokens::ink_faint())
                .child(if panes == 0 { "—".to_string() } else { format!("{panes} panes") }),
        );

        let label = self.labels.get(&item.worktree_path).copied();
        let pending = self.pending_worktrees.contains(&item.worktree_path);
        let leading_dot = if pending {
            pending_spinner(self.spin_phase)
        } else {
            status_dot(item.dot(), self.spin_phase)
        };
        let time_text = if pending { "Deleting…".to_string() } else { item.time_label(now) };
        div()
            .id(SharedString::from(format!("row-{}", item.id)))
            .relative()
            // The label's ribbon down the row's left edge, as on macOS.
            .when_some(label, |d, l| {
                d.child(
                    div()
                        .absolute()
                        .left(px(2.))
                        .top(px(9.))
                        .bottom(px(9.))
                        .w(px(3.))
                        .rounded(px(1.5))
                        .when(pending, |d| d.opacity(0.55))
                        .bg(l.colour()),
                )
            })
            .rounded(px(8.))
            .flex()
            .flex_row()
            .pl(px(10.))
            .pr(px(10.))
            .py(px(8.))
            .gap(px(7.))
            .when(selected, |d| d.bg(tokens::row_selected()))
            // The row a context menu is open on stays lit, as AppKit lights it.
            .when(!selected && menu_on, |d| d.bg(tokens::row_hover()))
            .when(!selected && !menu_on, |d| d.hover(|s| s.bg(tokens::row_hover())))
            .on_click({
                let id = id.clone();
                cx.listener(move |w, _: &ClickEvent, window, cx| w.select(id.clone(), window, cx))
            })
            .on_mouse_down(MouseButton::Right, cx.listener(move |w, e: &MouseDownEvent, _, cx| w.open_row_menu(id.clone(), e, cx)))
            .child(div().w(px(9.)).h(px(16.)).flex_none().flex().items_center().justify_center().child(leading_dot))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(pending, |d| d.opacity(0.55))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.))
                            .child(div().flex_1().min_w_0().one_line().text_size(px(12.)).line_height(px(16.)).text_color(tokens::ink()).child(item.title.clone()))
                            .child(div().flex_none().text_size(px(10.)).line_height(px(13.)).text_color(tokens::ink_faint()).child(time_text)),
                    )
                    .child(line2),
            )
    }

    fn terminal_column(
        &self,
        title: SharedString,
        pane_tabs: Option<gpui::AnyElement>,
        body: Option<gpui::AnyElement>,
        maximized: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = theme::rgb(theme::fg());
        let memory = self.memory.map(format_memory).unwrap_or_default();
        let header = div()
            .h(px(HEADER_H))
            .flex_none()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .bg(theme::rgb(theme::bg()))
            .child(drag_area())
            .when(platform::MAC && !self.sidebar_docked(), |d| d.pl(px(82.)))
            // Expand fleet when collapsed (compact or ⌘B), placed left of share.
            .when(!self.sidebar_visible, |d| {
                d.child(
                    chrome_icon("panel-left", false)
                        .when(platform::MAC, |d| d.ml(px(12.)))
                        .id("expand-sidebar")
                        .on_click(cx.listener(Self::toggle_sidebar)),
                )
            })
            // A link to the focused pane, as the macOS header's share button
            // makes one; the popover leads on to Settings ▸ Pairing.
            .child(
                chrome_icon("share", self.share.is_some())
                    .when(platform::MAC, |d| d.ml(px(if self.sidebar_visible { 12. } else { 2. })))
                    .id("share-pane")
                    .on_click(cx.listener(|w, e: &ClickEvent, _, cx| w.share_focused_pane(e, cx))),
            )
            .when(!memory.is_empty(), |d| {
                d.child(div().ml(px(6.)).font_family(SYSTEM).text_size(px(11.)).line_height(px(15.)).text_color(tokens::ink_dim()).child(memory))
            })
            .when(pane_tabs.is_none(), |d| {
                d.child(
                    // Truly centred, over the whole header.
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .max_w(px(520.))
                                .one_line()
                                .font_family(SYSTEM)
                                .text_size(px(12.)).line_height(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(title),
                        ),
                )
                .child(div().flex_1())
            })
            .when_some(pane_tabs, |d, tabs| {
                d.child(div().ml(px(6.)).mr(px(6.)).h_full().flex_1().min_w_0().flex().child(tabs))
            })
            .when(self.settings_open, |d| {
                // A glyph in a toolbar button, as the icons beside it: a
                // "×" character drew a size smaller than they are.
                d.child(
                    chrome_icon("x", false)
                        .when(platform::MAC, |d| d.mr(px(8.)))
                        .id("close-settings")
                        .on_click(cx.listener(Self::toggle_settings)),
                )
            })
            // Settings is a page of its own: no Browser to show beside it.
            .when(!self.browser_docked() && !self.settings_open, |d| d.child(self.browser_toggle(cx)))
            .when(!platform::MAC && !self.browser_docked(), |d| d.child(caption_buttons(maximized)));
        let body = match body {
            Some(b) => b,
            None => self.empty_agents_body(cx).into_any_element(),
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::bg()))
            .child(header)
            .child(body)
    }

    /// Extra vertical space reserved below `first_mate_dock` when the sidebar
    /// update card is visible (card height + 6px gap above it).
    pub(super) fn update_banner_extra_bottom(&self, cx: &Context<Self>) -> f32 {
        let u = self.updater.read(cx);
        if !u.banner_visible() {
            return 0.0;
        }
        let h = update_banner_height(u.state());
        if h > 0.0 { h + 6.0 } else { 0.0 }
    }

    /// Compact bottom-left sidebar update card placed below the First Mate dock
    /// on Windows/Linux.
    fn update_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.updater.read(cx).banner_visible() {
            return None;
        }
        let state = self.updater.read(cx).state().clone();
        let pill = |id: &'static str, label: &'static str, primary: Option<Rgba>| {
            let tint = primary.unwrap_or_else(tokens::ink_dim);
            let is_primary = primary.is_some();
            div()
                .id(id)
                .flex_none()
                .px(px(8.))
                .h(px(22.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .text_size(px(11.))
                .font_weight(if is_primary { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .border_1()
                .border_color(tokens::alpha(tint, if is_primary { 0.50 } else { 0.28 }))
                .text_color(tint)
                .when(is_primary, |d| d.bg(tokens::alpha(tint, 0.14)))
                .cursor_pointer()
                .hover(|s| s.bg(tokens::alpha(tint, 0.22)))
                .child(label)
        };
        let dismiss_icon = |id: &'static str| {
            div()
                .id(id)
                .size(px(18.))
                .flex_none()
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(tokens::row_hover()))
                .child(glyph("x", 10., tokens::ink_faint()))
        };
        let spinner = |tint: Rgba| {
            svg()
                .path(icon("spinner-arc"))
                .size(px(9.))
                .flex_none()
                .text_color(tint)
                .with_transformation(Transformation::rotate(percentage(
                    self.spin_phase as f32 / SPIN_STEPS as f32,
                )))
        };

        let (border, bg) = match &state {
            UpdateState::ReadyToInstall { .. } => {
                (tokens::alpha(tokens::running(), 0.35), tokens::alpha(tokens::running(), 0.07))
            }
            UpdateState::Failed { .. } => {
                (tokens::alpha(tokens::danger(), 0.35), tokens::alpha(tokens::danger(), 0.07))
            }
            _ => (tokens::alpha(tokens::accent(), 0.25), tokens::alpha(tokens::accent(), 0.05)),
        };

        let mut card = div()
            .id("update-banner")
            .flex_none()
            .when(!platform::MAC || self.side_tab.is_some(), |d| d.mt(px(6.)))
            .mb(px(10.))
            .mx(px(12.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .flex()
            .flex_col()
            .gap(px(6.))
            .font_family(SYSTEM);

        match state {
            UpdateState::Available(r) => {
                let header = div()
                    .h(px(18.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().flex_none().bg(tokens::accent()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens::ink())
                            .child(format!("v{} available", r.version)),
                    )
                    .child(dismiss_icon("update-banner-dismiss").on_click(cx.listener(
                        |w, _: &ClickEvent, _, cx| {
                            w.updater.update(cx, |u, cx| u.dismiss_banner(cx));
                        },
                    )));
                let mut actions = div().h(px(22.)).flex().flex_row().items_center().gap(px(6.));
                if r.download_url.is_some() {
                    actions = actions.child(
                        pill("update-banner-install", "Update", Some(tokens::accent())).on_click(
                            cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.updater.update(cx, |u, cx| u.download_update(cx));
                            }),
                        ),
                    );
                } else {
                    let url = r.html_url.clone();
                    actions = actions.child(
                        pill("update-banner-releases", "Releases", Some(tokens::accent())).on_click(
                            cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)),
                        ),
                    );
                }
                actions = actions.child(pill("update-banner-skip", "Skip", None).on_click(
                    cx.listener(|w, _: &ClickEvent, _, cx| {
                        w.updater.update(cx, |u, cx| u.skip_version(cx));
                    }),
                ));
                card = card.child(header).child(actions);
            }
            UpdateState::Downloading { release, downloaded, total } => {
                let (metric, frac) = match total.filter(|&t| t > 0) {
                    Some(t) => {
                        let f = (downloaded as f32 / t as f32).clamp(0.0, 1.0);
                        let pct = (f * 100.0).round() as u32;
                        (format!("{pct}%"), Some(f))
                    }
                    None => (updater::format_bytes(downloaded), None),
                };
                let header = div()
                    .h(px(18.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(spinner(tokens::accent()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens::ink())
                            .child(format!("Downloading v{}…", release.version)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(10.5))
                            .text_color(if frac.is_some() { tokens::accent() } else { tokens::ink_dim() })
                            .child(metric),
                    );
                card = card.child(header);
                if let Some(f) = frac {
                    card = card.child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(tokens::hairline())
                            .child(div().h_full().w(relative(f)).rounded(px(2.)).bg(tokens::accent())),
                    );
                }
            }
            UpdateState::Verifying(r) => {
                card = card.child(
                    div()
                        .h(px(18.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .child(spinner(tokens::accent()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .one_line()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens::ink())
                                .child(format!("Verifying v{}…", r.version)),
                        ),
                );
            }
            UpdateState::ReadyToInstall { release, .. } => {
                let header = div()
                    .h(px(18.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().flex_none().bg(tokens::running()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens::ink())
                            .child(format!("v{} ready to install", release.version)),
                    );
                let actions = div()
                    .h(px(22.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        pill("update-banner-restart", "Restart & Update", Some(tokens::running()))
                            .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.updater.update(cx, |u, cx| u.install_and_restart(cx));
                            })),
                    )
                    .child(pill("update-banner-later", "Later", None).on_click(cx.listener(
                        |w, _: &ClickEvent, _, cx| {
                            w.updater.update(cx, |u, cx| u.dismiss_banner(cx));
                        },
                    )));
                card = card.child(header).child(actions);
            }
            UpdateState::Installing(r) => {
                card = card.child(
                    div()
                        .h(px(18.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .child(spinner(tokens::accent()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .one_line()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens::ink())
                                .child(format!("Installing v{}…", r.version)),
                        ),
                );
            }
            UpdateState::Failed { message, retry, html_url } => {
                let header = div()
                    .h(px(18.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().flex_none().bg(tokens::danger()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens::danger())
                            .child(format!("Update failed: {message}")),
                    )
                    .child(dismiss_icon("update-banner-close").on_click(cx.listener(
                        |w, _: &ClickEvent, _, cx| {
                            w.updater.update(cx, |u, cx| u.dismiss_banner(cx));
                        },
                    )));
                let mut actions = div().h(px(22.)).flex().flex_row().items_center().gap(px(6.));
                if retry.is_some() {
                    actions = actions.child(
                        pill("update-banner-retry", "Retry", Some(tokens::danger())).on_click(
                            cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.updater.update(cx, |u, cx| u.download_update(cx));
                            }),
                        ),
                    );
                } else {
                    actions = actions.child(
                        pill("update-banner-retry", "Retry", Some(tokens::danger())).on_click(
                            cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.updater.update(cx, |u, cx| u.check_now(cx));
                            }),
                        ),
                    );
                }
                if let Some(url) = html_url {
                    actions = actions.child(
                        pill("update-banner-open", "Releases", None)
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url))),
                    );
                }
                card = card.child(header).child(actions);
            }
            _ => return None,
        }

        Some(card.into_any_element())
    }

    /// Empty right panel: every supported AI agent, lit when on PATH.
    fn empty_agents_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().id("empty-agents-list").flex().flex_col().gap(px(4.)).w(px(280.));
        for (i, info) in self.agents.iter().enumerate() {
            let url = info.install_url().unwrap_or("").to_string();
            let detected = info.detected;
            let glyph = info.glyph();
            let name: SharedString = info.agent.display_name().into();
            let status: SharedString = if detected { "Installed".into() } else { "Not installed".into() };
            let bright = if detected { 1.0 } else { 0.42 };
            let row = div()
                .id(("empty-agent", i))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(tokens::alpha(tokens::accent(), 0.12)))
                .on_click(cx.listener(move |_w, _: &ClickEvent, _, cx| {
                    if !url.is_empty() {
                        cx.open_url(&url);
                    }
                }))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(13.))
                        .text_color(tokens::alpha(if detected { tokens::ink() } else { tokens::ink_dim() }, bright))
                        .child(glyph),
                )
                .child(
                    div()
                        .flex_1()
                        .font_family(MONO)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens::alpha(if detected { tokens::ink() } else { tokens::ink_dim() }, bright))
                        .child(name),
                )
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(11.))
                        .text_color(tokens::alpha(tokens::ink_dim(), if detected { 0.85 } else { 0.4 }))
                        .child(status),
                );
            list = list.child(row);
        }

        div()
            .id("empty-agents")
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(theme::rgb(theme::bg()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .max_w(px(340.))
                    .px(px(24.))
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens::ink())
                            .child("Agents"),
                    )
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(11.))
                            .text_color(tokens::ink_dim())
                            .child("Installed agents are ready to use. Click any agent to open its install page."),
                    )
                    .child(list),
            )
    }

    /// No width of its own: a 16pt strip over the seam, a 1pt line in it.
    fn divider(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.divider_hover || self.dragging_divider;
        div()
            .id("column-divider")
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(width - 8.))
            .w(px(16.))
            .cursor_col_resize()
            .flex()
            .justify_center()
            .when(active, |d| d.bg(tokens::alpha(tokens::accent(), 0.10)))
            .on_hover(cx.listener(|w, h: &bool, _, cx| {
                w.divider_hover = *h;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_divider_down))
            .child(div().h_full().w(px(if active { 2. } else { 1. })).bg(if active { tokens::accent() } else { tokens::separator() }))
    }
}

/// A card's answer, on its way to the core or failed there.
#[derive(Clone, Debug, PartialEq)]
enum Submit {
    Sending,
    Failed(String),
}

/// What a card says under its kind label, without repeating the label
/// ("First Mate asks: …" under "First Mate asks").
/// `#n · name` for the pane a card came from — the user's name for it,
/// else the agent's title; just the name before the core has numbered it.
fn card_pane_tag(facts: Option<&core_client::PaneFacts>) -> Option<String> {
    let facts = facts?;
    let title = facts.custom_title.as_deref().or(facts.display_title.as_deref()).map(str::trim).filter(|t| !t.is_empty());
    match (facts.handle, title) {
        (Some(n), Some(t)) => Some(format!("#{n} · {t}")),
        (Some(n), None) => Some(format!("#{n}")),
        (None, Some(t)) => Some(t.to_string()),
        (None, None) => None,
    }
}

fn card_body(card: &core_client::Card) -> String {
    let text = card.message.trim();
    ["First Mate asks: ", "First Mate suggests: "]
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .unwrap_or(text)
        .to_string()
}

/// A core error in a few words for the card.
fn failure_text(e: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(e)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| e.to_string());
    if message.contains("no such card") {
        "Already answered elsewhere".into()
    } else if message.contains("onnect") || message.contains("os error") {
        "seahelm-core did not answer".into()
    } else {
        message
    }
}

fn short_name(path: &str) -> String {
    std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("Seahelm").to_string()
}

fn format_memory(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb < 1.0 {
        "<1 MB".into()
    } else if mb < 1024.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", mb / 1024.0)
    }
}

/// One line, clipped cleanly when the column is narrower.
///
/// Must keep `whitespace_nowrap()` alongside `text_ellipsis()`: in gpui 0.2.2,
/// `TextLayout::layout` captures `runs` in a `FnMut` measure closure and
/// mutates `runs` in place inside `truncate_line`. Without `whitespace_nowrap()`
/// (e.g. `text_ellipsis().line_clamp(1)`), a second Taffy measure pass at a
/// wider width misses the cache and passes the previously shrunk `runs[0].len`
/// against the full UTF-8 string, panicking in Windows DirectWrite whenever
/// that byte offset lands inside a multi-byte (CJK) character.
trait OneLine: gpui::Styled + Sized {
    fn one_line(self) -> Self {
        self.overflow_hidden().whitespace_nowrap().text_ellipsis()
    }
}
impl<T: gpui::Styled> OneLine for T {}

fn glyph(name: &str, size: f32, colour: Rgba) -> gpui::Svg {
    // Lucide draws inside a 2/24 margin where an SF Symbol fills its size.
    svg().path(icon(name)).size(px(size * 1.2)).flex_none().text_color(colour)
}

/// Off macOS the client draws the titlebar, so a header is where the window
/// is dragged from: a layer under the header's own controls (which occlude
/// it, so a click on one is still a click). It occludes the workspace and
/// column roots beneath it too — both call `.track_focus(...)`, whose
/// built-in `MouseDownEvent` handler calls `window.prevent_default()`, which
/// otherwise causes GPUI's Windows `WM_NCLBUTTONDOWN(HTCAPTION)` handler to
/// swallow the drag. On macOS the window server drags from the transparent
/// titlebar already.
fn drag_area() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .when(!platform::MAC, |d| d.occlude().window_control_area(WindowControlArea::Drag))
}

/// Minimise, maximise / restore and close, Windows-sized (46×40), at the
/// header's right end. The clicks are the platform's: each button is a
/// window control area, answered in the window's hit test.
fn caption_buttons(maximized: bool) -> impl IntoElement {
    let fg = theme::rgb(theme::fg());
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
        div()
            .id(id)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .window_control_area(area)
            .child(svg().path(icon(glyph)).size(px(10.)).flex_none().text_color(tokens::alpha(fg, 0.8)))
    };
    div()
        .h_full()
        .flex()
        .flex_row()
        .child(button("caption-min", "caption-min", WindowControlArea::Min).hover(|s| s.bg(tokens::row_hover())))
        .child(
            button("caption-max", if maximized { "caption-restore" } else { "caption-max" }, WindowControlArea::Max)
                .hover(|s| s.bg(tokens::row_hover())),
        )
        .child(button("caption-close", "caption-close", WindowControlArea::Close).hover(|s| s.bg(gpui::rgb(0xc42b1c))))
}

fn icon_button(name: &str, tint: Rgba) -> gpui::Div {
    div()
        .occlude()
        .flex_none()
        .when(platform::MAC, |d| d.size(px(26.)).rounded(px(7.)))
        .when(!platform::MAC, |d| d.w(px(36.)).h_full())
        .flex()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(tokens::row_hover()))
        .child(glyph(name, 12., tint))
}

/// A toolbar button in the header: 26×26 rounded on macOS, or full-height
/// rectangular on Windows/Linux to match the window caption buttons.
fn chrome_icon(name: &str, active: bool) -> gpui::Div {
    icon_button(name, if active { tokens::accent() } else { tokens::chrome_icon() })
}

/// `project` is the group's (main checkout, name) when the group is one
/// project: then `+` makes a worktree in it and `×` takes it off the list.
fn group_header(
    title: &str,
    first: bool,
    can_integrate: bool,
    project: Option<(String, String)>,
    base_override: Option<String>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let right_click_project = project.clone();
    let buttons = project.map(|(path, name)| {
        let (p2, n2) = (path.clone(), name.clone());
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .id(SharedString::from(format!("new-wt-{path}")))
                    .size(px(20.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.open_new_worktree(path.clone(), name.clone(), window, cx)))
                    .child(glyph("plus", 11., tokens::ink_faint())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("more-project-{p2}")))
                    .size(px(20.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(tokens::row_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |w, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            w.open_group_menu(p2.clone(), n2.clone(), e, cx);
                        }),
                    )
                    .child(glyph("ellipsis", 12., tokens::ink_faint())),
            )
    });
    div()
        // The spec's 13/7 come out tighter in AppKit's stack; these are
        // measured off the live window.
        .pt(px(if first { 0. } else { 6. }))
        .pb(px(1.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .when_some(right_click_project, |d, (path, name)| {
            d.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |w, e: &MouseDownEvent, _, cx| {
                    w.open_group_menu(path.clone(), name.clone(), e, cx);
                }),
            )
        })
        .child(div().text_size(px(11.)).line_height(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink_dim()).child(title.to_string()))
        .when_some(base_override, |d, b| {
            d.child(
                div()
                    .font_family(MONO)
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .text_color(tokens::ink_faint())
                    .child(b),
            )
        })
        .child(div().flex_1())
        .when(can_integrate, |d| d.child(glyph("merge", 11., tokens::ink_faint())))
        .when_some(buttons, |d, b| d.child(b))
}

/// How often the running spinner steps, and in how many steps it turns.
const SPIN_STEP: Duration = Duration::from_millis(200);
const SPIN_STEPS: u8 = 8;

/// One pane as `pane.register` takes it.
fn registration(name: &str, item: &fleet::Item) -> serde_json::Value {
    serde_json::json!({
        "pane": name,
        "worktree_path": item.worktree_path,
        "project": item.repository,
        "branch": item.branch,
    })
}

/// Muted spinner shown on a fleet row while delete/assessment is in flight
/// (matching macOS `DashboardOverviewView.busySpinner`).
fn pending_spinner(spin_phase: u8) -> gpui::AnyElement {
    svg()
        .path(icon("spinner-arc"))
        .size(px(9.))
        .flex_none()
        .text_color(tokens::ink_dim())
        .with_transformation(Transformation::rotate(percentage(spin_phase as f32 / SPIN_STEPS as f32)))
        .into_any_element()
}

fn status_dot(dot: Dot, spin_phase: u8) -> gpui::AnyElement {
    let text = |g: &'static str, c: Rgba| div().text_size(px(8.)).line_height(px(11.)).text_color(c).child(g).into_any_element();
    match dot {
        // A 9pt arc stepping round on the workspace's spin clock; every
        // spinner on one phase.
        Dot::Running => svg()
            .path(icon("spinner-arc"))
            .size(px(9.))
            .flex_none()
            .text_color(tokens::running())
            .with_transformation(Transformation::rotate(percentage(spin_phase as f32 / SPIN_STEPS as f32)))
            .into_any_element(),
        Dot::Waiting => text("●", tokens::attention()),
        Dot::Idle => text("○", tokens::idle()),
        Dot::Error => text("✕", tokens::danger()),
        Dot::Exited => text("◌", tokens::idle()),
        Dot::Unknown => text("◌", tokens::ink_faint()),
        Dot::Unseen => text("●", tokens::waiting()),
    }
}

/// What a PR badge says, piece by piece, as the app's row draws it
/// (`DashboardOverviewView.prAttributed`): `#12 ✓ approved`,
/// `#3 draft ✕`, `#4 merged`, `#5`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrTone {
    Dim,
    Faint,
    Merged,
    Good,
    Bad,
    Pending,
}

fn pr_badge_parts(pr: &core_client::Pr) -> Vec<(String, PrTone)> {
    let n = pr.number;
    let mut parts = match pr.state.as_str() {
        "merged" => return vec![(format!("#{n} merged"), PrTone::Merged)],
        "closed" => return vec![(format!("#{n} closed"), PrTone::Faint)],
        "draft" => vec![(format!("#{n} draft"), PrTone::Faint)],
        _ => vec![(format!("#{n}"), PrTone::Dim)],
    };
    match pr.checks.as_deref() {
        Some("passing") => parts.push((" \u{2713}".into(), PrTone::Good)),
        Some("failing") => parts.push((" \u{2715}".into(), PrTone::Bad)),
        Some("pending") => parts.push((" \u{25CF}".into(), PrTone::Pending)),
        _ => {}
    }
    match pr.review.as_deref() {
        Some("approved") => parts.push((" approved".into(), PrTone::Good)),
        Some("changes_requested") => parts.push((" changes".into(), PrTone::Bad)),
        _ => {}
    }
    parts
}

fn pr_badge(pr: &core_client::Pr) -> impl IntoElement {
    let mut d = div().flex_none().flex().flex_row().text_size(px(10.)).line_height(px(13.));
    for (text, tone) in pr_badge_parts(pr) {
        let colour = match tone {
            PrTone::Dim => tokens::ink_dim(),
            PrTone::Faint => tokens::ink_faint(),
            PrTone::Merged => tokens::merged(),
            PrTone::Good => tokens::running(),
            PrTone::Bad => tokens::danger(),
            PrTone::Pending => tokens::attention(),
        };
        d = d.child(div().text_color(colour).child(text));
    }
    d
}

#[cfg(test)]
mod pr_badge_tests {
    use super::*;

    fn text(state: &str, checks: Option<&str>, review: Option<&str>, n: u64) -> String {
        let pr = core_client::Pr {
            number: n,
            url: "u".into(),
            state: state.into(),
            checks: checks.map(Into::into),
            review: review.map(Into::into),
        };
        pr_badge_parts(&pr).into_iter().map(|(t, _)| t).collect()
    }

    /// The app's `testRowBadgeReadsLikeTheSummary`.
    #[test]
    fn row_badge_reads_like_the_summary() {
        assert_eq!(text("open", Some("passing"), Some("approved"), 12), "#12 \u{2713} approved");
        assert_eq!(text("draft", Some("failing"), None, 3), "#3 draft \u{2715}");
        assert_eq!(text("merged", None, None, 4), "#4 merged");
        assert_eq!(text("open", None, Some("review_required"), 5), "#5");
    }
}

/// Resolve a notification `FocusTarget` into a fleet worktree id and (when
/// known) the specific split-tree leaf matching `pane_session_key`.
fn resolve_focus_target(
    fleet: &Snapshot,
    panes: &HashMap<String, Panes>,
    target: &notify::FocusTarget,
) -> Option<(String, Option<LeafId>)> {
    let want_pane = target.pane_session_key.trim();
    if !want_pane.is_empty() {
        // First match by exact pane session key across open split trees: this
        // identifies both the worktree and the exact leaf even if path styles
        // differed between the core and git worktree list.
        for (id, p) in panes {
            if fleet.find(id).is_none() {
                continue;
            }
            for leaf in p.tree.leaves() {
                if pane_session(id, leaf) == want_pane {
                    return Some((id.clone(), Some(leaf)));
                }
            }
        }
        // Also check single-pane worktrees that have not been opened yet in
        // `self.panes` (their first pane is leaf 0).
        for item in fleet.groups.iter().flat_map(|g| g.items.iter()) {
            if pane_session(&item.id, 0) == want_pane {
                return Some((item.id.clone(), Some(0)));
            }
        }
    }
    let worktree_id = worktree_menu::resolve_fleet_id(fleet, &target.worktree_path)?;
    let leaf = if want_pane.is_empty() {
        None
    } else {
        panes
            .get(&worktree_id)
            .and_then(|p| p.tree.leaves().into_iter().find(|&l| pane_session(&worktree_id, l) == want_pane))
            .or_else(|| (pane_session(&worktree_id, 0) == want_pane).then_some(0))
    };
    Some((worktree_id, leaf))
}

/// Height (in logical pixels) of the bottom-left sidebar update card for a
/// given `UpdateState`, matching `Workspace::update_banner`'s vertical layout:
/// `py(7)*2 + border(2) + row1(18) = 34`, plus `gap(6) + row2` when present.
fn update_banner_height(state: &UpdateState) -> f32 {
    match state {
        UpdateState::Available(_) | UpdateState::ReadyToInstall { .. } | UpdateState::Failed { .. } => 62.0,
        UpdateState::Downloading { total: Some(t), .. } if *t > 0 => 44.0,
        UpdateState::Downloading { .. } | UpdateState::Verifying(_) | UpdateState::Installing(_) => 34.0,
        UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate { .. } => 0.0,
    }
}

#[cfg(test)]
mod card_pane_tag_tests {
    use super::*;

    #[test]
    fn update_banner_height_matches_card_layout() {
        let rel = updater::ReleaseInfo {
            version: "2.0.120".into(),
            html_url: "https://example.com".into(),
            asset_name: None,
            download_url: None,
            asset_size: None,
            sha256: None,
        };
        assert_eq!(update_banner_height(&UpdateState::Idle), 0.0);
        assert_eq!(update_banner_height(&UpdateState::Checking), 0.0);
        assert_eq!(update_banner_height(&UpdateState::UpToDate { latest: "2.0.120".into() }), 0.0);
        assert_eq!(update_banner_height(&UpdateState::Available(rel.clone())), 62.0);
        assert_eq!(
            update_banner_height(&UpdateState::Downloading { release: rel.clone(), downloaded: 10, total: Some(100) }),
            44.0
        );
        assert_eq!(
            update_banner_height(&UpdateState::Downloading { release: rel.clone(), downloaded: 10, total: None }),
            34.0
        );
        assert_eq!(update_banner_height(&UpdateState::Verifying(rel.clone())), 34.0);
        assert_eq!(
            update_banner_height(&UpdateState::ReadyToInstall { release: rel.clone(), staged_path: "x".into() }),
            62.0
        );
        assert_eq!(update_banner_height(&UpdateState::Installing(rel)), 34.0);
        assert_eq!(
            update_banner_height(&UpdateState::Failed { message: "err".into(), retry: None, html_url: None }),
            62.0
        );
    }

    #[test]
    fn names_the_pane_by_handle_and_title() {
        let mut f = core_client::PaneFacts { handle: Some(10), display_title: Some("Fix login".into()), ..Default::default() };
        assert_eq!(card_pane_tag(Some(&f)).as_deref(), Some("#10 · Fix login"));
        f.custom_title = Some("改名测试".into());
        assert_eq!(card_pane_tag(Some(&f)).as_deref(), Some("#10 · 改名测试"));
        f.custom_title = None;
        f.display_title = Some("  ".into());
        assert_eq!(card_pane_tag(Some(&f)).as_deref(), Some("#10"));
        f.handle = None;
        assert_eq!(card_pane_tag(Some(&f)), None);
        assert_eq!(card_pane_tag(None), None);
    }

    #[test]
    fn resolve_focus_target_matches_split_pane_and_windows_paths() {
        let wt1 = "C:/Users/Test/Documents/workspace/seahelm";
        let wt2 = "C:/Users/Test/Documents/workspace/hq";
        let snap = Snapshot {
            groups: vec![Group {
                title: "ws".into(),
                path: wt1.into(),
                items: vec![
                    Item { id: wt1.into(), worktree_path: wt1.into(), ..Item::default() },
                    Item { id: wt2.into(), worktree_path: wt2.into(), ..Item::default() },
                ],
                folder: false,
            }],
            error: None,
        };
        let mut tree = SplitTree::default();
        let leaf1 = tree.split(Axis::Horizontal);
        let mut panes = HashMap::new();
        panes.insert(wt1.to_string(), Panes { tree, ..Panes::default() });

        // Exact split pane session match finds worktree + non-zero leaf.
        let t_split = notify::FocusTarget {
            worktree_path: r"C:\Users\Test\Documents\workspace\seahelm".into(),
            pane_session_key: pane_session(wt1, leaf1),
        };
        assert_eq!(resolve_focus_target(&snap, &panes, &t_split), Some((wt1.into(), Some(leaf1))));

        // Unopened worktree leaf 0 matches by pane session key even without worktree path.
        let t_unopened = notify::FocusTarget {
            worktree_path: String::new(),
            pane_session_key: pane_session(wt2, 0),
        };
        assert_eq!(resolve_focus_target(&snap, &panes, &t_unopened), Some((wt2.into(), Some(0))));

        // Worktree-only target matches across Windows slash/case/extended-prefix differences.
        let t_wt = notify::FocusTarget {
            worktree_path: r"\\?\C:\users\test\Documents\workspace\hq\".into(),
            pane_session_key: String::new(),
        };
        assert_eq!(resolve_focus_target(&snap, &panes, &t_wt), Some((wt2.into(), None)));
    }
}
