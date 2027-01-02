import AppKit
import QuartzCore

// MARK: - DashboardDelegate

protocol DashboardDelegate: AnyObject {
    func dashboardDidSelectProject(_ project: String, thread: String)
    func dashboardDidRequestEnterProject(_ project: String)
    func dashboardDidReorderCards(order: [String])
    /// The row's Delete. Keyed by worktree path: a row is a worktree, and a
    /// worktree with no registered agent (a pane that never spoke) must still
    /// be deletable — the old pane-id key silently dropped those.
    func dashboardDidRequestDeleteWorktree(path: String)
    /// The row's Return: the same thing as `/return @worktree`.
    func dashboardDidRequestReturnWorktree(path: String)
    func dashboardDidRequestCloseRepo(_ project: String)
    func dashboardDidSetProjectBaseBranch(repoPath: String, branch: String?)
    func dashboardDidChangeSelection(_ dashboard: DashboardViewController)
    func dashboardDidRequestBrowseFiles(worktreePath: String)
}

extension DashboardDelegate {
    func dashboardDidSetProjectBaseBranch(repoPath: String, branch: String?) {}
}

// MARK: - PaneDisplayInfo

/// One split pane, for the fully-expanded "Group by Pane" fleet rows.
struct PaneDisplayInfo {
    let stationId: String   // Station.id — the leaf's surface
    let handle: Int?        // seahelm-core's stable #n (CoreLink.handles); nil until it lists the pane
    let title: String       // per-pane title (PaneTitleResolver)
    let status: AgentStatus
    let isFocused: Bool      // the worktree's last-focused pane
    /// Finished a turn nobody has looked at (`PaneInfo.unseenCompletion`).
    var unseenCompletion = false
}

// MARK: - WorktreeRowInfo

struct WorktreeRowInfo {
    let name: String        // display name like "Agent-Alpha"
    let project: String     // repo display name
    let thread: String      // branch name
    let paneStatuses: [AgentStatus]     // per-pane statuses, in leaf order
    /// Worktree-level status from the aggregator (most recently changed pane).
    let rolledUpStatus: AgentStatus
    let mostRecentMessage: String       // message from most recently updated pane
    let lastUserPrompt: String          // most recent user prompt text
    let mostRecentPaneIndex: Int
    let totalDuration: String   // "HH:MM:SS" format
    let roundDuration: String   // "HH:MM:SS" format
    let station: Station
    let worktreePath: String    // needed to lazily create the terminal

    /// Row identity. Deliberately the worktree path and nothing else.
    ///
    /// This used to be a pane's `Station.id` — whichever of the worktree's panes
    /// happened to be registered first. Closing that pane changed the row's
    /// identity, `selectedWorktreeId` stopped matching any row, and the "validate
    /// the selection" fallback then landed on the *first row of the whole fleet*:
    /// close a split pane in one worktree and the terminal jumped to another one.
    /// A worktree outlives every pane inside it, so its path is the only identity
    /// that can't die underneath the selection.
    var id: String { worktreePath }
    let paneCount: Int          // number of split panes (1 = no badge)
    let paneStations: [Station]  // all pane stations in leaf order
    let isMainWorktree: Bool    // true = base repo, false = git worktree
    let tasks: [TaskItem]              // webhook-tracked task items
    let activityEvents: [ActivityEvent]
    let lastActivityAge: String        // "3m"/"2h" since last real activity ("" if unknown)
    let lastActivityAt: Date?
    let gitStats: WorktreeGitStats?    // diff size + ahead/behind (nil until first resolve)
    /// Focused (last-selected) pane title for First Mate fleet rows.
    let currentPaneTitle: String
    /// Running / activity age for that focused pane (compact: `12s` / `3m`).
    let currentPaneRunTime: String
    /// When that focused pane's current round started, while it is running — the
    /// instant `currentPaneRunTime` counts from, for clients that tick it themselves.
    var currentPaneRunningSince: Date? = nil
    /// Per-pane rows for the expanded "Group by Pane" mode (leaf order).
    var panes: [PaneDisplayInfo] = []
    /// The row's ribbon colour, from `WorktreeLabelStore`. Nil = unlabelled.
    var label: SessionLabel?
    /// Quiet for a day with nothing left to PR — see `WorktreeCleanupPolicy`.
    var isCleanupCandidate = false
    /// The branch's newest PR on GitHub, with its CI and review (`WorktreePRStore`).
    var prStatus: WorktreePRStatus?
    /// A pane here finished a turn nobody has looked at yet.
    var hasUnseenCompletion = false

    /// Rolled-up status for display/grouping. Computed once by the aggregator —
    /// the pane that changed status most recently — and carried here rather than
    /// re-derived, so the dashboard row and the tab badge cannot disagree about
    /// what the same worktree is doing.
    var status: String {
        rolledUpStatus.rawValue.lowercased()
    }

    /// Convenience: backward-compatible lastMessage
    var lastMessage: String {
        mostRecentMessage
    }
}

// MARK: - DashboardViewController

class DashboardViewController: NSViewController {
    enum LayoutMetrics {
        static let leftColumnWidth: CGFloat = 300
    }

    weak var dashboardDelegate: DashboardDelegate?

    /// Set by MainWindowController. Called when the user drills into a terminal so the
    /// keyboard mode can switch to .insert.
    var onEnterTerminal: (() -> Void)?
    /// Set by MainWindowController. Opens the island's command bar with a prefill
    /// (`""` just focuses it) — the single command surface since the fleet
    /// column's composer was removed.
    var onRequestCommandBar: ((String) -> Void)?
    /// Set by MainWindowController. Called when the user requests the new-worktree creator.
    var onRequestNewWorktree: (() -> Void)?
    /// The "+" on a project group header was clicked. Args: the project title and
    /// the rect + view to anchor the create popover to.
    var onAddWorktreeToProject: ((String, NSRect, NSView) -> Void)?
    /// The fleet header "+" was clicked: open the folder picker to add a repo.
    var onRequestAddRepo: (() -> Void)?

    /// Hold/resume the fleet row rebuild while an anchored form is open.
    func setFleetRenderPaused(_ paused: Bool) {
        overviewView.isRenderPaused = paused
        // Resuming renders the rows that were held; point the ↑↓ ring at the
        // selection among them.
        if !paused, firstMateSideOpen { syncOverviewFocusCounts() }
    }

    /// Set by TabCoordinator during setup
    weak var stationManager: StationManager?

    /// Set by MainWindowController — forwards split events to TerminalCoordinator
    weak var splitContainerDelegate: SplitContainerDelegate?

    /// The selected fleet row's id — i.e. the selected worktree's path.
    ///
    /// Named for the worktree, not the pane, on purpose: it survives every pane
    /// inside that worktree being split, slept, or closed. See `WorktreeRowInfo.id`.
    var selectedWorktreeId: String = ""

    /// Deprecated layout alias for chrome collapse (SSOT is `ChromeLayoutState`):
    /// - `.split` == sidebar expanded (`!chrome.isCollapsed`)
    /// - `.terminal` == sidebar collapsed (`chrome.isCollapsed`)
    enum ViewMode: Equatable { case split, terminal }
    private(set) var viewMode: ViewMode = .split
    /// Fired after view-mode mirrors chrome collapse (keyboard NORMAL/INSERT).
    /// Ask MainWindow to toggle chrome sidebar collapse (⌘B / legacy shims).
    var onRequestToggleChromeCollapse: (() -> Void)?
    /// Ask MainWindow to set chrome collapse (ViewMode / enter-terminal paths).
    var onRequestSetChromeCollapsed: ((Bool) -> Void)?
    /// Ask MainWindow to run `ChromeLayoutState.selectPane` (re-click collapses).
    var onRequestSelectChromePane: ((ChromeLeftPane) -> Void)?
    /// File / changelog overlay title for the chrome terminal header (`nil` = restore pane title).
    var onCenterOverlayTitleChange: ((String?) -> Void)?

    /// Last worktree the user actually committed into (split/terminal). Backs the
    /// mode-1 ⇄ mode-2 back-key toggle.
    private(set) var lastCommittedWorktreePath: String?
    /// Fires whenever the lit chrome header tool should change (mode or side switch).
    /// `nil` means no pane lit (sidebar collapsed).
    var onActiveToolChanged: ((ChromeLeftPane?) -> Void)?

    let focusController = DashboardFocusController()
    private var isInDState: Bool { focusController.mode != .idle }

    private var leftColumnWidthExpanded: NSLayoutConstraint?
    private var leftColumnWidthCollapsed: NSLayoutConstraint?
    private var isLeftColumnCollapsed = false

    /// Worktree paths idle > 8h — collapsed under the expander in the popover list.
    var idleWorktreePaths: Set<String> = []

    var selectedPaneIndex: Int {
        agents.firstIndex(where: { $0.id == selectedWorktreeId }) ?? 0
    }

    /// Cached SplitContainerView per worktree path
    private var splitContainers: [String: SplitContainerView] = [:]

    /// Currently visible split container in the focus panel
    private(set) var activeSplitContainer: SplitContainerView?

    // Data
    private(set) var agents: [WorktreeRowInfo] = []

    // Left-Right layout
    private let leftRightContainer = NSView()
    private let leftRightFocusPanel = FocusPanelView()
    // Left column content host — overview + side panel swap (no outer width/collapse;
    // WindowChromeController owns column chrome). Exposed for MainWindow embedding.
    let navigatorHostView = NSView()
    /// Terminal / focus-panel host for the chrome terminal slot.
    let terminalHostView = NSView()
    private var leftColumnContainer: NSView { navigatorHostView }
    private(set) lazy var sidePanelVC: WorktreeSidePanelViewController = {
        let vc = WorktreeSidePanelViewController(worktreePath: nil)
        vc.delegate = self
        return vc
    }()
    /// The Schedules panel: global, so it never follows the selection.
    private(set) lazy var schedulesVC: SchedulesPanelViewController = {
        let vc = SchedulesPanelViewController()
        vc.onClose = { [weak self] in self?.onRequestSelectChromePane?(.firstMate) }
        vc.onOpenRun = { [weak self] path, sessionKey in self?.openScheduledRun(worktreePath: path, sessionKey: sessionKey) }
        vc.onOpenReport = { [weak self] path in self?.openScheduleReport(path) }
        return vc
    }()

    /// Title of the worktree's current pane — the same `focusedId` the terminal
    /// chrome header follows, so First Mate and the header never disagree.
    private func currentPaneTitle(forWorktree path: String) -> String? {
        guard let tree = stationManager?.tree(forPath: path),
              let stationId = PaneTitleResolver.focusedStationId(in: tree),
              let pane = Fleet.shared.panes(forWorktree: path)
                .first(where: { $0.id == stationId })
        else { return nil }
        return PaneTitleResolver.title(for: pane)
    }

    // Center overlay
    private var centerOverlay: CenterOverlayView?
    private var centerOverlayOnDismiss: (() -> Void)?

    // First Mate full-window conversation mode (center column + dedicated
    // Browser/Files context rooted at `~/.config/seahelm/first-mate`).
    private(set) var isShowingFirstMateChat = false
    private var firstMateChatVC: FirstMateChatViewController?
    var onFirstMateChatModeChange: ((Bool) -> Void)?

    // MARK: - Browser

    /// The Browser column's content slot (chrome hosts it, as it does
    /// `terminalHostView`): the selected worktree's `BrowserPaneView`.
    let browserHostView = NSView()
    /// Each worktree's Browser, by worktree path. Outlives the worktree's panes
    /// (closing the last terminal keeps its tabs); dropped with the worktree.
    private(set) var browserPanes: [String: BrowserPaneView] = [:]
    /// The worktree whose Browser is in `browserHostView`.
    private var shownBrowserPath: String?
    /// The chrome's Browser header, whose strip shows the tabs.
    var browserHeaderProvider: (() -> BrowserHeaderView?)?
    private var browserHeaderWired = false
    /// Something was opened while the Browser was off screen: show it.
    var onRequestShowBrowser: (() -> Void)?
    /// The Browser on screen lost its last tab: hide it.
    var onRequestHideBrowser: (() -> Void)?
    /// The selection moved to another worktree: show or hide the Browser
    /// column as that worktree last had it.
    var onSelectedBrowserVisibility: ((Bool) -> Void)?
    /// Where each worktree's tabs are kept across launches.
    var browserTabStore: BrowserTabStore = .shared

    /// The compact pane tab strip is owned by the window chrome header. The
    /// dashboard drives its contents and selection but does not own the view.
    var paneStripProvider: (() -> EditTabStripView?)?
    /// Compact: whether the header shows the pane tab strip.
    var onHoistedStripsChange: ((HeaderStripMode) -> Void)?

    /// Narrow-window compact presentation (fleet collapsed + optional pane tabs).
    private(set) var isCompactActive = false

    /// Apply compact from the window width observer. Presentation-only.
    func setCompactActive(_ active: Bool) {
        guard isCompactActive != active else { return }
        isCompactActive = active
        refreshCompactPresentationIfNeeded()
    }

    /// The Browser column is on screen (as a column or the compact drawer):
    /// the Terminal column presents its panes as tabs. Presentation only — the
    /// split tree is not touched, so hiding Browser brings the layout back.
    private(set) var isBrowserVisible = false

    func setBrowserVisible(_ visible: Bool) {
        guard isBrowserVisible != visible else { return }
        isBrowserVisible = visible
        firstMateChatVC?.setDocsOpen(visible)
        refreshCompactPresentationIfNeeded()
        // A Browser leaving the screen takes nothing with it: keys typed into
        // a hidden page, and ⌘W closing a tab nobody sees, go to the terminal.
        if !visible, let responder = view.window?.firstResponder as? NSView,
           responder.isDescendant(of: browserHostView) {
            if isShowingFirstMateChat {
                firstMateChatVC?.focusComposer()
            } else {
                focusActiveTerminal()
            }
        }
    }

    /// The Browser fills the window in Terminal's place (`WindowChromeController
    /// .browserMaximized`). Filling takes the keyboard into the Browser; the
    /// terminal it was in is out of sight. Giving the room back leaves it there.
    private(set) var isBrowserMaximized = false

    func setBrowserMaximized(_ maximized: Bool) {
        guard isBrowserMaximized != maximized else { return }
        isBrowserMaximized = maximized
        if maximized, !keyboardIsInBrowser, let wt = activeContextPath {
            browserPane(for: wt).focusContent()
        }
    }

    /// The keyboard is somewhere in the Browser column.
    var keyboardIsInBrowser: Bool {
        guard let responder = view.window?.firstResponder as? NSView else { return false }
        return responder.isDescendant(of: browserHostView)
    }

    /// Re-apply zoom / pane tab strip after split, close, or focus changes.
    func refreshCompactPresentationIfNeeded() {
        if let split = activeSplitContainer {
            finalizePaneLayout(focusTerminal: false, tree: split.tree)
        } else {
            syncHoistedStrips()
        }
    }

    /// True when the Terminal column presents the worktree's panes as tabs —
    /// compact, or Browser shown.
    var wantsPaneTabFocus: Bool {
        CompactMode.shouldShowPaneTabs(compactActive: isCompactActive,
                                       browserVisible: isBrowserVisible,
                                       paneCount: activeSplitContainer?.tree?.paneIds.count ?? 0)
    }

    /// True once the chrome's strip has had its callbacks wired to this VC.
    private var paneStripCallbacksWired = false

    /// The chrome-owned pane tab strip, its callbacks wired on first use.
    private func chromePaneStrip() -> EditTabStripView? {
        guard let strip = paneStripProvider?() else { return nil }
        if !paneStripCallbacksWired {
            paneStripCallbacksWired = true
            strip.onSelect = { [weak self] id in self?.selectPaneTab(id) }
        }
        return strip
    }

    private var currentWorktreePath: String? {
        (agents.first(where: { $0.id == selectedWorktreeId }) ?? agents.first)?.worktreePath
    }

    /// Workspace path driving the Browser and Files columns: First Mate's
    /// directory while its conversation page is shown, otherwise the selected worktree.
    var activeContextPath: String? {
        isShowingFirstMateChat ? FirstMatePane.directory : currentWorktreePath
    }

    // `?` keyboard cheat-sheet overlay. The command line itself is the Island's
    // (the Helm); the fleet column has no composer of its own.
    private var helpOverlay: KeyboardHelpOverlay?

    // Fleet overview (spread First Mate). Full-bleed in .overview mode; can also
    // open as a 392pt left side panel over the terminal in .worktree mode.

    private lazy var overviewView: DashboardOverviewView = {
        let view = DashboardOverviewView()
        view.currentPaneTitleProvider = { [weak self] path in
            self?.currentPaneTitle(forWorktree: path)
        }
        return view
    }()
    private var firstMateSideOpen = false
    /// Which content the left side column currently shows (.none = collapsed).
    private enum SidePane { case none, firstMate, files, schedules }
    private var currentSide: SidePane = .none
    /// The row the user has explicitly clicked in the overview. Empty until the
    /// first click, so nothing is pre-selected (no stale default highlight).
    private var overviewSelectedId: String = ""
    /// Vertical nav ring over the overview (worktree rows → orders row → command
    /// input). Lives here (not in the view) because visuals need `agents`.
    private var overviewFocus = OverviewFocusModel(worktreeCount: 0)
    /// Worktree awaiting a debounced terminal preview, and its timer. Walking the
    /// list must not re-parent Metal surfaces on every keystroke — see
    /// `schedulePreview(path:)`.
    private var pendingPreviewPath: String?
    private var previewDebounceWork: DispatchWorkItem?
    /// How long ↑↓ must settle before the terminal actually swaps. Long enough to
    /// coalesce a fast key-repeat burst, short enough to feel live.
    private static let previewDebounce: TimeInterval = 0.12

    // Empty state — supported agents (bright when on PATH, dim + click-to-install otherwise)
    private let emptyStateView = EmptyFleetAgentsView()

    // MARK: - First responder

    override var acceptsFirstResponder: Bool { isInDState || viewMode != .terminal }

    // MARK: - View lifecycle

    override func loadView() {
        let root = DashboardRootView()
        root.wantsLayer = true
        root.setAccessibilityIdentifier("dashboard.view")
        self.view = root

        setupLeftRightLayout()
        setupEmptyState()

        // Content hosts are live once chrome mounts them; empty state starts hidden.
        leftRightContainer.isHidden = false

        // Fleet overview (spread First Mate). Full-bleed in .overview mode; in a
        // worktree it docks into the left column (same region as Files and Schedules,
        // pushing the terminal right — not a floating overlay).
        overviewView.onSelectWorktree = { [weak self] path in
            self?.handleWorktreeRowClick(path: path)
        }
        // Pane row (expanded "Group by Pane"): enter the worktree, then focus
        // the specific pane once its split container is embedded.
        overviewView.onSelectPane = { [weak self] path, stationId in
            self?.handlePaneRowClick(path: path, stationId: stationId)
        }
        // Row context menu → the delegate's assess-then-tear-down path.
        overviewView.onDeleteWorktree = { [weak self] path in
            self?.dashboardDelegate?.dashboardDidRequestDeleteWorktree(path: path)
        }
        // Labels are local polish with their own store, so they neither travel
        // through the coordinators nor wait for the next list rebuild. `agents`
        // takes the label as well: several paths hand it back to the overview
        // before the coordinator's next pass re-reads the store.
        overviewView.onSetLabel = { [weak self] path, label in
            guard let self else { return }
            WorktreeLabelStore.shared.set(label, forWorktree: path)
            for index in agents.indices where agents[index].worktreePath == path {
                agents[index].label = label
            }
            overviewView.setLabel(label, forWorktree: path)
        }
        overviewView.onReturnWorktree = { [weak self] path in
            self?.dashboardDelegate?.dashboardDidRequestReturnWorktree(path: path)
        }
        overviewView.onCloseProject = { [weak self] project in
            self?.dashboardDelegate?.dashboardDidRequestCloseRepo(project)
        }
        overviewView.onSetProjectBaseBranch = { [weak self] repoPath, branch in
            self?.dashboardDelegate?.dashboardDidSetProjectBaseBranch(repoPath: repoPath, branch: branch)
        }
        overviewView.onGroupingChanged = { [weak self] in
            guard let self else { return }
            overviewSelectedId = overviewView.selectedId
            syncOverviewFocusCounts()
        }
        // "+" on a project group header: the anchored create form, scoped to that
        // project. The window owns the create itself (it holds the repo map and the
        // worktree-create path), so forward the click with its anchor view.
        overviewView.onAddWorktree = { [weak self] project, rect, anchor in
            self?.onAddWorktreeToProject?(project, rect, anchor)
        }
        // Header "+": the folder picker that adds a whole repo.
        overviewView.onAddRepo = { [weak self] in
            self?.onRequestAddRepo?()
        }
    }

    // MARK: - `?` keyboard help overlay

    /// Toggle the `?` keyboard cheat-sheet over the dashboard.
    func toggleHelp() {
        if helpOverlay != nil { dismissHelp(); return }
        let overlay = KeyboardHelpOverlay()
        overlay.onDismiss = { [weak self] in self?.dismissHelp() }
        overlay.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(overlay)
        NSLayoutConstraint.activate([
            overlay.topAnchor.constraint(equalTo: view.topAnchor),
            overlay.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            overlay.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            overlay.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        helpOverlay = overlay
    }

    private func dismissHelp() {
        helpOverlay?.removeFromSuperview()
        helpOverlay = nil
    }

    /// Close the topmost transient overlay (currently only the help sheet).
    /// Returns true if it dismissed something so the caller stops propagating Esc.
    @discardableResult
    private func closeTopmostOverlay() -> Bool {
        if helpOverlay != nil { dismissHelp(); return true }
        return false
    }

    // MARK: - Public API

    /// Light the fleet row while Delete (or Return's tear-down) is assessing or
    /// removing the worktree — a `git fetch` can sit for seconds with nothing
    /// else on screen.
    func setWorktreePending(path: String, pending: Bool) {
        overviewView.setWorktreePending(path, pending: pending)
    }

    /// `changedWorktreePath` narrows the in-place refresh to one card when the
    /// caller knows only that worktree's status changed; nil refreshes all cards.
    func updatePanes(_ newPanes: [WorktreeRowInfo], changedWorktreePath: String? = nil) {
        let oldIds = Set(agents.map { $0.id })
        let newIds = Set(newPanes.map { $0.id })
        let structureChanged = oldIds != newIds

        #if DEBUG
        if structureChanged, !oldIds.isEmpty {
            let added = newIds.subtracting(oldIds)
            let removed = oldIds.subtracting(newIds)
            NSLog("DashboardVC.updatePanes: structureChanged — added=%@ removed=%@", "\(added)", "\(removed)")
        }
        #endif

        agents = newPanes

        // First-run / screenshot empty state: both columns must agree. Feeding
        // the overview real rows while the terminal slot shows the agent list
        // left a selected fleet row over an install panel.
        let showEmptyFleet = agents.isEmpty || DebugFlags.forceEmptyState
        let fleetRows = showEmptyFleet ? [] : agents

        // Refresh the overview whenever the First Mate side column is on screen.
        // Without this check, an open First Mate sidebar showed the fleet frozen
        // at the state it had when opened.
        if firstMateSideOpen {
            overviewView.selectedId = showEmptyFleet ? "" : overviewSelectedId
            // A structure change (a worktree came or went) has to repaint every
            // row regardless of which one's status moved.
            overviewView.update(fleetRows, changedWorktreePath: structureChanged ? nil : changedWorktreePath)
            syncOverviewFocusCounts()
        }

        if isInDState {
            focusController.refreshCards(cruiseOrder.map(\.id))
            applyKeyboardFocusVisuals()
        }

        // Agents install list only while the fleet itself is empty — never over
        // a selected worktree's terminal.
        if showEmptyFleet {
            emptyStateView.reload()
            emptyStateView.isHidden = isShowingFirstMateChat
            if !isShowingFirstMateChat {
                terminalHostView.addSubview(emptyStateView) // keep above focus panel
            }
            leftRightContainer.isHidden = true
            leftRightFocusPanel.isHidden = true
            sidePanelVC.setWorktree(isShowingFirstMateChat ? FirstMatePane.directory : nil)
            return
        } else {
            emptyStateView.isHidden = true
            leftRightFocusPanel.isHidden = false
            leftRightContainer.isHidden = false
        }

        // Validate the selection. Now that a row is keyed by its worktree path,
        // this only fires when the selected worktree itself is gone (deleted, or
        // its last pane closed) — not when a pane inside it comes and goes, which
        // is what used to bounce the selection onto an unrelated worktree.
        if !agents.contains(where: { $0.id == selectedWorktreeId }) {
            selectedWorktreeId = agents.first?.id ?? ""
        }
        pruneBrowserPanes()

        if structureChanged {
            rebuildFocusLayout()
        } else {
            reembedSplitContainerIfDetached()
        }
        syncSidePanelToSelection()
        // Keep compact pane tab titles current (the strip diffs internally).
        refreshPaneTabsIfActive()
    }

    private func syncSidePanelToSelection() {
        sidePanelVC.setWorktree(activeContextPath)
        syncBrowserToSelection()
    }

    /// Re-embed the split container if it was detached (e.g. after a tab switch),
    /// but only when the dashboard is visible and no terminal already holds focus
    /// (avoids stealing focus during periodic status/branch refreshes).
    private func reembedSplitContainerIfDetached() {
        if activeSplitContainer == nil, view.window != nil,
           !(view.window?.firstResponder is GhosttyNSView) {
            embedSplitContainerForSelectedPane()
        }
    }

    func detachTerminals() {
        activeSplitContainer?.removeFromSuperview()
        activeSplitContainer = nil
        activeSplitWorktreePath = nil
    }

    /// Point "current" at `path` from outside the UI — a chat command doing what
    /// committing a selection on the desktop does, so both sides agree on which
    /// worktree bare prose steers.
    ///
    /// The worktree need not be staffed: the cursor still moves, and the caller
    /// tells the user there is no agent to talk to yet.
    func commitWorktreeSelection(path: String, focusTerminal: Bool = false) {
        lastCommittedWorktreePath = path
        guard agents.contains(where: { $0.worktreePath == path }) else { return }
        selectPane(byWorktreePath: path, focusTerminal: focusTerminal)
        overviewSelectedId = selectedWorktreeId
        // Push the highlight onto the overview so a programmatic commit (e.g. launch
        // restore, chat steering) moves the selected row just like a click does.
        if !overviewView.isHidden {
            overviewView.selectedId = overviewSelectedId
            overviewView.update(agents)
            syncOverviewFocusCounts()
        }
    }

    func selectPane(byWorktreePath path: String, focusTerminal: Bool = true) {
        guard let agent = agents.first(where: { $0.worktreePath == path }) else { return }
        if isShowingFirstMateChat {
            setFirstMateChatVisible(false, restoreTerminalFocus: false)
        }
        let changed = agent.id != selectedWorktreeId
        if changed {
            dismissCenterOverlay()
        }
        selectedWorktreeId = agent.id
        detachTerminals()
        embedSplitContainerForSelectedPane(focusTerminal: focusTerminal)
        syncSidePanelToSelection()
        if changed {
            syncOverviewHighlightToSelection()
            notifySelectionChanged()
        }
    }

    /// Move the fleet list's highlight (and the focus ring's index) onto the
    /// selected worktree. Every way of bringing a pane on screen funnels
    /// through `selectPane` — the CLI's `pane focus`, a fork revealing its new
    /// pane, the forked badge, a notification — and only the row click and
    /// `⌃⇥` used to move the highlight, so the terminal changed while the list
    /// stayed on the previous worktree.
    private func syncOverviewHighlightToSelection() {
        guard overviewSelectedId != selectedWorktreeId else { return }
        overviewSelectedId = selectedWorktreeId
        if let index = overviewView.orderedRows.firstIndex(where: { $0.id == selectedWorktreeId }) {
            _ = overviewFocus.jumpToWorktree(index)
        }
        if overviewView.isHidden || !overviewView.moveSelection(to: overviewSelectedId, animated: false) {
            overviewView.selectedId = overviewSelectedId
            if !overviewView.isHidden { overviewView.update(agents) }
        }
    }

    // MARK: - View mode (alias of chrome collapse)

    /// Request a chrome collapse change. Layout width is owned by chrome — this
    /// only asks MainWindow to update `ChromeLayoutState`.
    func setViewMode(_ mode: ViewMode) {
        guard mode != viewMode else { return }
        onRequestSetChromeCollapsed?(mode == .terminal)
    }

    /// Mirror chrome collapse into the deprecated `ViewMode` alias and apply
    /// content-only side effects (no local column width constraints).
    /// `animated` says a chrome collapse animation is in flight. Re-embedding a
    /// split container reparents Ghostty surfaces — hundreds of milliseconds of
    /// synchronous main-thread work — and landing that mid-slide froze the main
    /// thread for the animation's whole duration, so ⌘B only ever showed its end
    /// state. Hold it until the slide is done.
    func adoptChromeCollapse(_ collapsed: Bool, activePane: ChromeLeftPane?, animated: Bool = false) {
        isLeftColumnCollapsed = collapsed
        let mode: ViewMode = collapsed ? .terminal : .split
        viewMode = mode
        let settleDelay = animated ? ChromeLayoutMetrics.collapseAnimationDuration : 0

        if collapsed {
            if firstMateSideOpen { flushPendingPreview() }
            schedulesVC.setOnScreen(false)
            lastCommittedWorktreePath = agents.first(where: { $0.id == selectedWorktreeId })?.worktreePath
                ?? lastCommittedWorktreePath
            DispatchQueue.main.asyncAfter(deadline: .now() + settleDelay) { [weak self] in
                guard let self, self.viewMode == .terminal else { return }
                self.embedSplitContainerForSelectedPane(focusTerminal: true)
            }
        } else {
            switch activePane {
            case .files:
                openFilesColumn()
                currentSide = .files
            case .schedules:
                openSchedulesColumn()
                currentSide = .schedules
            case .firstMate, .none:
                openFirstMateColumn()
                currentSide = .firstMate
            }
            lastCommittedWorktreePath = agents.first(where: { $0.id == selectedWorktreeId })?.worktreePath
                ?? lastCommittedWorktreePath
            // Same reasoning as the collapse branch — the first embed after a
            // cold start is the most expensive one there is.
            DispatchQueue.main.asyncAfter(deadline: .now() + settleDelay) { [weak self] in
                guard let self, self.viewMode == .split else { return }
                if self.activeSplitContainer == nil {
                    self.embedSplitContainerForSelectedPane(focusTerminal: false)
                }
                self.view.window?.makeFirstResponder(self)
            }
        }
        notifyActiveTool()
    }

    /// Compute + publish the single lit chrome header tool from the current state.
    private func notifyActiveTool() {
        let pane: ChromeLeftPane?
        if isLeftColumnCollapsed {
            pane = nil
        } else {
            switch currentSide {
            case .firstMate: pane = .firstMate
            case .files:     pane = .files
            case .schedules: pane = .schedules
            case .none:      pane = nil
            }
        }
        onActiveToolChanged?(pane)
    }

    /// Dock the overview into the left column (worktree First Mate) so expanding
    /// it pushes the terminal right — consistent with Files and Schedules.
    private func mountOverviewInColumn() {
        overviewView.removeFromSuperview()
        overviewView.translatesAutoresizingMaskIntoConstraints = false
        overviewView.layer?.backgroundColor = NSColor.clear.cgColor
        leftColumnContainer.addSubview(overviewView)
        NSLayoutConstraint.activate([
            overviewView.topAnchor.constraint(equalTo: leftColumnContainer.topAnchor),
            overviewView.leadingAnchor.constraint(equalTo: leftColumnContainer.leadingAnchor),
            overviewView.trailingAnchor.constraint(equalTo: leftColumnContainer.trailingAnchor),
            overviewView.bottomAnchor.constraint(equalTo: leftColumnContainer.bottomAnchor),
        ])
    }

    /// First Mate icon → chrome `selectPane(.firstMate)` (re-click collapses).
    func toggleFirstMateSide() { onRequestSelectChromePane?(.firstMate) }

    /// Cmd+B: forward to chrome collapse SSOT (restores last pane on expand).
    func toggleSidebarDefaultDashboard() {
        onRequestToggleChromeCollapse?()
    }

    private func openFirstMateColumn() {
        firstMateSideOpen = true
        sidePanelVC.view.isHidden = true          // First Mate replaces the Files content
        hideSchedules()
        mountOverviewInColumn()
        overviewView.isHidden = false
        overviewView.selectedId = overviewSelectedId
        overviewView.update(agents)
    }

    private func openFilesColumn() {
        closeFirstMateSide()                      // undock First Mate if it was showing
        hideSchedules()
        sidePanelVC.view.isHidden = false
    }

    private func openSchedulesColumn() {
        closeFirstMateSide()
        sidePanelVC.view.isHidden = true
        schedulesVC.view.isHidden = false
        schedulesVC.setOnScreen(true)
    }

    private func hideSchedules() {
        schedulesVC.view.isHidden = true
        schedulesVC.setOnScreen(false)
    }

    /// A scheduled project task's run: its worktree, on its pane when that
    /// is still there. A worktree the fleet does not list is left alone.
    func openScheduledRun(worktreePath: String, sessionKey: String?) {
        if let sessionKey, let station = StationRegistry.shared.station(forSessionName: sessionKey) {
            handlePaneRowClick(path: worktreePath, stationId: station.id)
        } else {
            enterWorktree(byWorktreePath: worktreePath)
        }
    }

    /// A research report opens in the selected worktree's Browser; with no
    /// worktree to host one, in the system's app for it.
    private func openScheduleReport(_ path: String) {
        if agents.contains(where: { $0.id == selectedWorktreeId }) {
            openFile(path: path)
        } else {
            NSWorkspace.shared.open(URL(fileURLWithPath: path))
        }
    }

    /// Undock First Mate: restore the Files panel in the column.
    private func closeFirstMateSide() {
        guard firstMateSideOpen else { return }
        firstMateSideOpen = false
        overviewView.isHidden = true
        overviewView.removeFromSuperview()
        sidePanelVC.view.isHidden = false
    }

    /// Open the fleet overview as the left column (⌘E / title-bar dashboard icon).
    func enterOverview() { onRequestSetChromeCollapsed?(false) }

    /// Force the initial expanded First Mate state at launch when chrome has not
    /// already restored a pane. Does not override a collapsed sidebar or a
    /// restored Files or Schedules selection.
    func activateInitialSplit() {
        if viewMode == .split, currentSide == .none || currentSide == .firstMate {
            openFirstMateColumn()
            currentSide = .firstMate
        }
        if activeSplitContainer == nil, !agents.isEmpty {
            embedSplitContainerForSelectedPane(focusTerminal: false)
        }
        notifyActiveTool()
    }

    /// Persist the current First Mate / terminal selection via the dashboard delegate.
    private func notifySelectionChanged() {
        dashboardDelegate?.dashboardDidChangeSelection(self)
    }

    /// Open the island's command bar with `prefill`. The fleet column no longer
    /// carries a composer, so every command entry point funnels here.
    func startNewCommand(prefill: String = "/new ") {
        onRequestCommandBar?(prefill)
    }

    /// Drill into a specific worktree without changing the chrome sidebar state.
    /// Clicking a row is what sets the overview's selection highlight.
    /// `⌃⇥` / `⌃⇧⇥`: switch to `path` and slide the fleet-list highlight onto it.
    ///
    /// This used to go through `selectTab(forWorktree:)` → `selectPane`, which
    /// swaps the terminal content but never touches the overview's selection — so
    /// the content changed while the fleet list (and the First Mate panel showing
    /// it) stayed highlighted on the previous worktree. Everything the highlight
    /// needs is here: the row id, the focus ring's index, and the animation.
    func cycleToWorktree(path: String) {
        selectPane(byWorktreePath: path)
        overviewSelectedId = selectedWorktreeId
        if let index = overviewView.orderedRows.firstIndex(where: { $0.path == path }) {
            _ = overviewFocus.jumpToWorktree(index)
        }
        guard !overviewView.isHidden else {
            overviewView.selectedId = overviewSelectedId
            return
        }
        if !overviewView.moveSelection(to: overviewSelectedId, animated: true) {
            overviewView.selectedId = overviewSelectedId
            overviewView.update(agents)
        }
    }

    func enterWorktree(byWorktreePath path: String) {
        selectPane(byWorktreePath: path)
        overviewSelectedId = selectedWorktreeId
        // If the overview is on screen (fleet full-screen, or docked as the First
        // Mate side panel), move its selection highlight to the clicked row.
        if !overviewView.isHidden {
            overviewView.selectedId = overviewSelectedId
            overviewView.update(agents)
        }
    }

    var isLeftColumnCollapsedState: Bool { isLeftColumnCollapsed }

    @discardableResult
    func toggleLeftColumnCollapse() -> Bool {
        onRequestToggleChromeCollapse?()
        return isLeftColumnCollapsed
    }

    /// Expand via chrome SSOT if currently collapsed.
    func expandLeftColumnIfCollapsed() {
        guard isLeftColumnCollapsed else { return }
        onRequestSetChromeCollapsed?(false)
    }

    /// Fleet status line was removed with the left bottom bar; kept as a no-op so
    /// the existing caller compiles. (Could move into the status bar later.)
    func updateFleetSummary(repos: Int, worktrees: Int, hidden: Int) {}

    // MARK: - Layout

    private func rebuildFocusLayout() {
        if let selected = agents.first(where: { $0.id == selectedWorktreeId }) ?? agents.first {
            selectedWorktreeId = selected.id
            // Only embed when the dashboard is visible to avoid stealing
            // surfaces from the active repo tab's split container.
            if view.window != nil {
                embedSplitContainerForSelectedPane()
            }
        }
    }

    // MARK: - Setup: Empty State

    /// With no worktrees the terminal side lists every supported AI agent —
    /// lit when on PATH, dimmed otherwise; any row opens that agent's install
    /// page. The fleet's "Add project" tile remains the left-side first-run
    /// entry. The view covers the focus panel's slot so nothing stale shows through.
    private func setupEmptyState() {
        emptyStateView.translatesAutoresizingMaskIntoConstraints = false
        emptyStateView.isHidden = true
        emptyStateView.setAccessibilityIdentifier("dashboard.emptyState")
        // Hosted in the terminal slot so it remains visible after chrome reparents hosts.
        terminalHostView.addSubview(emptyStateView)
        NSLayoutConstraint.activate([
            emptyStateView.topAnchor.constraint(equalTo: terminalHostView.topAnchor),
            emptyStateView.leadingAnchor.constraint(equalTo: terminalHostView.leadingAnchor),
            emptyStateView.trailingAnchor.constraint(equalTo: terminalHostView.trailingAnchor),
            emptyStateView.bottomAnchor.constraint(equalTo: terminalHostView.bottomAnchor),
        ])
    }

    // MARK: - Setup: Left-Right

    private func setupLeftRightLayout() {
        // Content hosts are slotted into WindowChromeController by MainWindow —
        // they are not laid out as a side-by-side pair inside dashboard.view.
        // leftRightContainer remains a visibility flag for empty-state toggles.
        leftRightContainer.translatesAutoresizingMaskIntoConstraints = false
        leftRightContainer.wantsLayer = true
        leftRightContainer.isHidden = true
        leftRightContainer.setAccessibilityIdentifier("dashboard.layout.left-right")
        leftRightContainer.setAccessibilityElement(true)

        // --- Navigator host: overview + side panel content swap (no width chrome) ---
        navigatorHostView.translatesAutoresizingMaskIntoConstraints = false
        navigatorHostView.wantsLayer = true
        navigatorHostView.layer?.cornerRadius = 0
        navigatorHostView.layer?.masksToBounds = true
        // Transparent so chrome sidebar vibrancy shows through.
        navigatorHostView.layer?.backgroundColor = NSColor.clear.cgColor
        navigatorHostView.setAccessibilityIdentifier("dashboard.leftColumn")

        // Worktree list (handed to the sidebar's Worktrees tab as worktreesTabView).


        addChild(sidePanelVC)
        sidePanelVC.view.translatesAutoresizingMaskIntoConstraints = false
        navigatorHostView.addSubview(sidePanelVC.view)
        addChild(schedulesVC)
        schedulesVC.view.translatesAutoresizingMaskIntoConstraints = false
        schedulesVC.view.isHidden = true
        navigatorHostView.addSubview(schedulesVC.view)

        // --- Terminal host: focus panel fills the chrome terminal slot ---
        terminalHostView.translatesAutoresizingMaskIntoConstraints = false
        terminalHostView.wantsLayer = true
        terminalHostView.layer?.backgroundColor = NSColor.clear.cgColor
        terminalHostView.setAccessibilityIdentifier("dashboard.terminalHost")

        leftRightFocusPanel.translatesAutoresizingMaskIntoConstraints = false
        leftRightFocusPanel.setCornerMask(
            [.layerMinXMinYCorner, .layerMaxXMinYCorner, .layerMinXMaxYCorner, .layerMaxXMaxYCorner],
            radius: 0
        )
        terminalHostView.addSubview(leftRightFocusPanel)

        // Width/collapse constraints are retired as window chrome — chrome owns
        // sidebar width. Keep inactive stubs so existing toggle helpers compile
        // until Task 5b rewires collapse to ChromeLayoutState.
        leftColumnWidthExpanded = navigatorHostView.widthAnchor.constraint(equalToConstant: LayoutMetrics.leftColumnWidth)
        leftColumnWidthCollapsed = navigatorHostView.widthAnchor.constraint(equalToConstant: 0)
        leftColumnWidthExpanded?.isActive = false
        leftColumnWidthCollapsed?.isActive = false
        isLeftColumnCollapsed = false
        navigatorHostView.alphaValue = 1

        NSLayoutConstraint.activate([
            sidePanelVC.view.topAnchor.constraint(equalTo: navigatorHostView.topAnchor),
            sidePanelVC.view.leadingAnchor.constraint(equalTo: navigatorHostView.leadingAnchor),
            sidePanelVC.view.trailingAnchor.constraint(equalTo: navigatorHostView.trailingAnchor),
            sidePanelVC.view.bottomAnchor.constraint(equalTo: navigatorHostView.bottomAnchor),
            schedulesVC.view.topAnchor.constraint(equalTo: navigatorHostView.topAnchor),
            schedulesVC.view.leadingAnchor.constraint(equalTo: navigatorHostView.leadingAnchor),
            schedulesVC.view.trailingAnchor.constraint(equalTo: navigatorHostView.trailingAnchor),
            schedulesVC.view.bottomAnchor.constraint(equalTo: navigatorHostView.bottomAnchor),

            leftRightFocusPanel.topAnchor.constraint(equalTo: terminalHostView.topAnchor),
            leftRightFocusPanel.leadingAnchor.constraint(equalTo: terminalHostView.leadingAnchor),
            leftRightFocusPanel.bottomAnchor.constraint(equalTo: terminalHostView.bottomAnchor),
            leftRightFocusPanel.trailingAnchor.constraint(equalTo: terminalHostView.trailingAnchor),
        ])
    }

    // MARK: - Split container embedding

    private var activeSplitWorktreePath: String?

    /// Embed the selected agent's split container into the focus panel.
    /// `focusTerminal: false` is used for live nav preview — it keeps the dashboard
    /// VC as first responder so arrow keys keep driving the nav ring.
    func embedSplitContainerForSelectedPane(focusTerminal: Bool = true) {
        guard let agent = agents.first(where: { $0.id == selectedWorktreeId }) ?? agents.first else { return }
        let worktreePath = agent.worktreePath

        let container = leftRightFocusPanel.terminalContainer

        // Skip re-embed if the same split container is already active for this
        // worktree — but still hand it the keyboard when asked (e.g. committing
        // into mode 3 after a split-mode live preview already embedded it).
        if let active = activeSplitContainer,
           active.superview === container,
           activeSplitWorktreePath == worktreePath {
            finalizePaneLayout(focusTerminal: focusTerminal)
            return
        }

        // Hold reference to previous view for crossfade
        let previousSplitView = activeSplitContainer
        activeSplitContainer = nil
        activeSplitWorktreePath = nil

        // Get or create SplitContainerView
        let splitView: SplitContainerView
        if let cached = splitContainers[worktreePath] {
            splitView = cached
        } else {
            splitView = SplitContainerView(frame: container.bounds)
            splitView.delegate = splitContainerDelegate
            splitContainers[worktreePath] = splitView
        }

        // Populate surface views from StationRegistry
        guard let tree = stationManager?.tree(forPath: worktreePath) else { return }
        var surfaceViews: [String: NSView] = [:]
        for leaf in tree.allLeaves {
            if let station = StationRegistry.shared.station(forId: leaf.stationId) {
                // Asleep panes keep surface nil on purpose — recreating here while
                // leaving isAsleep set made Wake a no-op. The placeholder's Wake
                // button is the only way back.
                if Station.shouldCreateSurfaceOnEmbed(
                    hasSurface: station.surface != nil, isAsleep: station.isAsleep
                ) {
                    let stationId = leaf.stationId
                    _ = station.create(in: container, workingDirectory: worktreePath, paneSessionKey: station.paneSessionKey) { [weak splitView] in
                        // Async backend: register the view once creation finishes
                        guard let splitView, let termView = station.view else { return }
                        splitView.surfaceViews[stationId] = termView
                        splitView.layoutTree()
                    }
                }
                if let termView = station.view {
                    surfaceViews[leaf.stationId] = termView
                }
            }
        }
        splitView.surfaceViews = surfaceViews

        // Embed with a short crossfade — a hard cut swaps the whole terminal
        // surface in one frame and reads as a flash.
        splitView.frame = container.bounds
        splitView.autoresizingMask = [.width, .height]
        splitView.alphaValue = previousSplitView == nil ? 1 : 0
        container.addSubview(splitView)
        splitView.tree = tree
        activeSplitContainer = splitView
        activeSplitWorktreePath = worktreePath

        if let previousSplitView {
            NSAnimationContext.runAnimationGroup({ context in
                context.duration = 0.15
                context.timingFunction = CAMediaTimingFunction(name: .easeOut)
                splitView.animator().alphaValue = 1
            }, completionHandler: {
                // Only detach if a later switch hasn't already re-embedded it.
                if previousSplitView !== self.activeSplitContainer {
                    previousSplitView.removeFromSuperview()
                }
                previousSplitView.alphaValue = 1
            })
        }
        syncSidePanelToSelection()

        finalizePaneLayout(focusTerminal: focusTerminal, tree: tree)
    }

    /// Shared tail for `embedSplitContainerForSelectedPane`: applies zoom + the
    /// pane tab strip in compact (or restores the spatial split), then takes
    /// keyboard focus when asked. Never re-enters embed (no recursion).
    private func finalizePaneLayout(focusTerminal: Bool, tree: SplitTree? = nil) {
        let paneCount = (tree ?? activeSplitContainer?.tree)?.paneIds.count ?? 0
        let paneTabs = CompactMode.shouldShowPaneTabs(compactActive: isCompactActive,
                                                      browserVisible: isBrowserVisible,
                                                      paneCount: paneCount)
        if paneTabs {
            applyZoomToFocusedLeaf()
            refreshPaneTabs()
        } else if let container = activeSplitContainer, container.zoomedLeafId != nil {
            // Leaving tab presentation: drop the zoom so the spatial split returns.
            container.zoomedLeafId = nil
            container.layoutTree()
        }
        syncHoistedStrips()

        // Focus the active leaf — defer to let the view hierarchy settle.
        // Skipped during nav preview so the dashboard VC keeps first responder.
        guard focusTerminal else { return }

        if paneTabs {
            focusZoomedLeaf()
        } else {
            focusActiveTerminalLeaf(tree: tree)
        }
    }

    private func syncHoistedStrips() {
        if isShowingFirstMateChat {
            onHoistedStripsChange?(.none)
            return
        }
        onHoistedStripsChange?(CompactMode.headerStripMode(compactActive: isCompactActive,
                                                           showsPaneTabs: wantsPaneTabFocus))
    }

    /// Make the active split leaf's Ghostty view first responder (immediate +
    /// deferred attempt, in case the hierarchy hasn't settled yet).
    private func focusActiveTerminalLeaf(tree: SplitTree? = nil) {
        // The Browser fills the window: the terminal is out of sight, so the
        // keyboard goes to the worktree's Browser instead.
        if isBrowserMaximized {
            if let wt = activeContextPath {
                let pane = browserPane(for: wt)
                DispatchQueue.main.async { pane.focusContent() }
            }
            return
        }
        guard !isShowingFirstMateChat else { return }
        guard let tree = tree ?? activeSplitContainer?.tree else { return }
        let leafToFocus = tree.allLeaves.first(where: { $0.id == tree.focusedId }) ?? tree.allLeaves.first
        if let leaf = leafToFocus,
           let station = StationRegistry.shared.station(forId: leaf.stationId),
           let termView = station.view {
            // Immediate attempt (works when hierarchy is stable)
            termView.window?.makeFirstResponder(termView)
            // Deferred attempt (catches cases where the hierarchy hasn't settled yet)
            DispatchQueue.main.async {
                if !(termView.window?.firstResponder is GhosttyNSView) {
                    termView.window?.makeFirstResponder(termView)
                }
            }
        }
    }

    func invalidateSplitContainer(forPath path: String) {
        let container = splitContainers[path]
        container?.removeFromSuperview()
        if activeSplitContainer === container {
            activeSplitContainer = nil
            activeSplitWorktreePath = nil
        }
        splitContainers.removeValue(forKey: path)
    }

    // MARK: - Dashboard Navigation (D-state)

    func enterDashboardNavigation() {
        guard !isInDState else { return }

        let snapshot = DashboardFocusController.Snapshot(
            firstResponder: view.window?.firstResponder,
            focusedWorktreePath: agents.first(where: { $0.id == selectedWorktreeId })?.worktreePath
        )
        focusController.captureSnapshot(snapshot)

        let cardIds = cruiseOrder.map(\.id)
        let initial = snapshot.focusedWorktreePath
            .flatMap { path in agents.first(where: { $0.worktreePath == path })?.id }
            ?? (selectedWorktreeId.isEmpty ? nil : selectedWorktreeId)
        focusController.enterFocusLayout(cardIds: cardIds, initialId: initial)

        view.window?.makeFirstResponder(self)
        applyKeyboardFocusVisuals()
        applyDimOverlayIfNeeded()
    }

    func exitDashboardNavigation(restoreSnapshot: Bool) {
        guard isInDState else { return }

        let snapshot = focusController.snapshot
        tearDownNavVisuals()

        // A cancelling exit (Esc) undoes any live preview by restoring the pre-nav
        // selection. A committing exit (Return) keeps whatever is currently previewed.
        if restoreSnapshot,
           let path = snapshot?.focusedWorktreePath,
           let original = agents.first(where: { $0.worktreePath == path }),
           original.id != selectedWorktreeId {
            selectPane(byWorktreePath: path)
        }

        if restoreSnapshot, let snap = snapshot, let responder = snap.firstResponder,
           (responder as? NSView)?.window != nil {
            view.window?.makeFirstResponder(responder)
        } else {
            DispatchQueue.main.async { [weak self] in
                guard let self, let container = self.activeSplitContainer, let tree = container.tree else { return }
                let focusedId = tree.focusedId
                if let leaf = tree.allLeaves.first(where: { $0.id == focusedId }),
                   let termView = container.surfaceViews[leaf.stationId] {
                    self.view.window?.makeFirstResponder(termView)
                }
            }
        }
    }

    /// Visual/state teardown for `exitDashboardNavigation`. Drops the focus ring, dim
    /// overlays, and exits the focus controller. Deliberately does NOT restore the
    /// first responder — the caller owns that decision.
    private func tearDownNavVisuals() {
        focusController.exit()
        clearKeyboardFocusVisuals()
        clearDimOverlay()
    }

    // MARK: - D-state visual helpers

    private func applyKeyboardFocusVisuals() {
        clearKeyboardFocusVisuals()
        switch focusController.focusedTarget {
        case .none: return
        case .bigPanel:
            leftRightFocusPanel.isKeyboardFocused = true
        case .card:
            break
        }
    }

    private func clearKeyboardFocusVisuals() {
        leftRightFocusPanel.isKeyboardFocused = false
    }

    private func applyDimOverlayIfNeeded() {
        leftRightFocusPanel.showDimOverlay(opacity: 0.05)
    }

    private func clearDimOverlay() {
        leftRightFocusPanel.hideDimOverlay()
    }

    // MARK: - D-state key handling

    /// The dashboard answers only three bare keys now: `?` for the cheat-sheet,
    /// Esc to close an overlay / leave the focus ring, and the `/ @ #` command
    /// prefixes (in `handleNavKey`). Worktree movement is `⌃⇥` / `⌃⇧⇥` at the window
    /// level — the old `hjkl` / `{}` / `1–9` / `i d c f m n` ring is gone, so
    /// everything else falls through to the responder chain.
    override func keyDown(with event: NSEvent) {
        if viewMode != .terminal, !isInDState {
            handleNavKey(event); return
        }
        guard isInDState else { super.keyDown(with: event); return }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

        if event.keyCode == 53 {  // Esc closes overlays first, then exits nav
            if closeTopmostOverlay() { return }
            if flags.isEmpty { exitDashboardNavigation(restoreSnapshot: true); return }
        }
        if flags.isDisjoint(with: [.command, .control, .option]), event.characters == "?" {
            toggleHelp(); return
        }
        super.keyDown(with: event)
    }

    /// The D-state card ring, in fleet-list display order.
    ///
    /// The ring used to be `agents.map(\.id)` — discovery order — while the list on
    /// screen is grouped and sorted by `WorktreeGroupingMode`. Under any grouping but
    /// the default that made `hjkl` and `1–9` walk an order the eye can't see. The
    /// rendered order is the only one that matches, so it is the ring; the raw
    /// agent order survives only as a fallback for before the overview first
    /// rendered (launching straight into terminal mode).
    var cruiseOrder: [(id: String, path: String)] {
        overviewView.orderedRows.isEmpty
            ? agents.map { (id: $0.id, path: $0.worktreePath) }
            : overviewView.orderedRows
    }

    /// Worktree paths in display order, for the window-level `⌃⇥` worktree cycle.
    var cruiseOrderPaths: [String] { cruiseOrder.map(\.path) }

    // MARK: - Overview (fleet) keyboard handling

    /// Keyboard handling while the overview drives the keyboard (modes 1 & 2).
    ///
    /// The vertical nav ring that used to live here (↑↓ / `jk` walking rows,
    /// `⏎`/`→` committing forward, `{}` group jumps, `1–9`) is gone: worktrees move
    /// with the window-level `⌃⇥` / `⌃⇧⇥` cycle, and rows are still clickable.
    /// What stays is what isn't worktree movement — Tab's region cycle, `?`, and the
    /// island's command prefixes.
    private func handleNavKey(_ event: NSEvent) {
        if event.keyCode == 53 {  // Esc closes overlays (help, …)
            if closeTopmostOverlay() { return }
            return
        }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard flags.isDisjoint(with: [.command, .control, .option]) else { super.keyDown(with: event); return }
        if event.keyCode == 48 { handleNavTab(); return }                // Tab
        switch event.charactersIgnoringModifiers {
        case "?": toggleHelp()
        case let ch? where ch == "/" || ch == "@" || ch == "#": onRequestCommandBar?(ch)
        default: super.keyDown(with: event)
        }
    }

    /// Execute a focus-ring effect: highlight rows/cards, live-preview the
    /// terminal in mode 2, and hand focus to/from the command field.
    private func applyOverviewEffect(_ effect: OverviewFocusModel.Effect) {
        switch effect {
        case .none:
            break
        case .previewWorktree(let i):
            guard let row = overviewView.orderedRows[safeIndex: i] else { break }
            let selectionChanged = row.id != overviewSelectedId
            overviewSelectedId = row.id
            overviewView.selectedId = row.id
            overviewView.update(agents)
            // Persist the highlighted row immediately so a quit during the
            // preview debounce still restores this worktree, not the previous one.
            if selectionChanged || selectedWorktreeId != row.id {
                selectedWorktreeId = row.id
                notifySelectionChanged()
            }
            if viewMode == .split { schedulePreview(path: row.path) }
        }
    }

    private func handleNavTab() {
        // Tab advances the outer region cycle (panes → sidebar → titlebar/chrome
        // header → helm).
        let forward = !(NSApp.currentEvent?.modifierFlags.contains(.shift) ?? false)
        (view.window?.windowController as? MainWindowController)?
            .cycleKeyboardRegion(forward: forward)
    }

    /// Compact drawer: after a fleet/file pick, slide the overlay shut so the
    /// terminal keeps the full width (the click already switched content).
    private func dismissCompactDrawerIfNeeded() {
        guard isCompactActive, !isLeftColumnCollapsed else { return }
        onRequestSetChromeCollapsed?(true)
    }

    /// Click on a fleet row:
    /// - different row: switch worktrees and hand the keyboard to the active pane
    /// - already-selected row: reclaim terminal keyboard focus (sidebar stays open)
    /// Test seam for the row-click path (the click itself arrives via a closure).
    func handleWorktreeRowClickForTesting(path: String) { handleWorktreeRowClick(path: path) }

    /// What the fleet list — and the First Mate panel that renders it — is
    /// currently highlighting, which is not always the selected pane.
    var overviewSelectedIdForTesting: String { overviewView.selectedId }
    /// The row actually painted as selected, nil when the selection has no row.
    var renderedOverviewSelectionForTesting: String? { overviewView.renderedSelectedRowIDForTesting }
    var hasCenterOverlayForTesting: Bool { centerOverlay != nil }

    /// Pane row click in "Group by Pane": drill into the worktree, then focus
    /// the clicked pane's leaf. The split container may still be settling, so the
    /// focus attempt is deferred (mirrors `focusActiveTerminalLeaf`).
    private func handlePaneRowClick(path: String, stationId: String) {
        enterWorktree(byWorktreePath: path)
        guard let container = activeSplitContainer, let tree = container.tree,
              let leaf = tree.allLeaves.first(where: { $0.stationId == stationId }) else {
            dismissCompactDrawerIfNeeded()
            return
        }
        tree.focusedId = leaf.id
        if wantsPaneTabFocus {
            // Panes are tabs: show the picked one, not just focus it behind the zoom.
            refreshCompactPresentationIfNeeded()
        } else {
            container.layoutTree()
        }
        DispatchQueue.main.async { [weak self] in
            self?.focusActiveTerminalLeaf(tree: tree)
        }
        dismissCompactDrawerIfNeeded()
    }

    private func handleWorktreeRowClick(path: String) {
        // A click commits immediately — cancel any queued live-preview so it
        // can't race the embed and leave focus on the previous worktree.
        previewDebounceWork?.cancel()
        previewDebounceWork = nil
        pendingPreviewPath = nil

        guard let i = overviewView.orderedRows.firstIndex(where: { $0.path == path }) else {
            // Not a fleet row (orders card path, stale list) — drill in as before.
            enterWorktree(byWorktreePath: path)
            dismissCompactDrawerIfNeeded()
            return
        }
        let row = overviewView.orderedRows[i]
        // Land the ring on the clicked row so a following ⌃⇥ continues from here
        // rather than from wherever the selection was last.
        _ = overviewFocus.jumpToWorktree(i)

        // Mouse click must focus the terminal. The old split-mode path used
        // preview-without-focus so ↑↓ keyboard live-nav could keep the dashboard
        // as first responder — that ring is gone, and leaving `tree.focusedId`
        // lit while Ghostty is not first responder made panes look focused but
        // reject typing until a second click.
        if row.id == overviewSelectedId, activeSplitWorktreePath == path {
            focusActiveTerminalLeaf()
            dismissCompactDrawerIfNeeded()
            return
        }
        enterWorktree(byWorktreePath: path)
        dismissCompactDrawerIfNeeded()
    }

    /// Coalesce live-follow previews while the user walks the fleet list.
    ///
    /// `previewWorktree` detaches and re-parents Metal-backed terminal surfaces —
    /// far too heavy to run on every arrow key. Doing it synchronously per
    /// keystroke stalled the main thread and made fast ↑↓ navigation drop keys
    /// ("press it several times before it moves"). The highlight still updates
    /// synchronously; only the terminal swap waits for the user to settle.
    private func schedulePreview(path: String) {
        pendingPreviewPath = path
        previewDebounceWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, let p = self.pendingPreviewPath else { return }
            self.pendingPreviewPath = nil
            self.previewDebounceWork = nil
            self.previewWorktree(path: p)
        }
        previewDebounceWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.previewDebounce, execute: work)
    }

    /// Flush a queued First Mate preview so quit/save sees the terminal that
    /// matches the highlighted row.
    func flushPendingPreviewForPersistence() {
        flushPendingPreview()
    }

    /// Apply a pending debounced preview now. Any path that hands the keyboard to
    /// the terminal must call this first — it assumes the embed already happened,
    /// so a still-queued preview would leave the user in the *previous*
    /// worktree's terminal.
    private func flushPendingPreview() {
        previewDebounceWork?.cancel()
        previewDebounceWork = nil
        guard let path = pendingPreviewPath else { return }
        pendingPreviewPath = nil
        previewWorktree(path: path)
    }

    /// Live-follow in mode 2: swap the right-hand terminal to `path` without
    /// stealing keyboard focus from the nav ring. Selection identity is already
    /// updated (and persisted) by `applyOverviewEffect`; this only embeds.
    private func previewWorktree(path: String) {
        guard let agent = agents.first(where: { $0.worktreePath == path }) else { return }
        selectedWorktreeId = agent.id
        guard activeSplitWorktreePath != path else { return }
        detachTerminals()
        embedSplitContainerForSelectedPane(focusTerminal: false)
        syncSidePanelToSelection()
    }

    /// Re-clamp the focus ring after the fleet list rebuilt.
    private func syncOverviewFocusCounts() {
        // Follow the selection by identity, not by position. The fleet list is
        // re-sorted by status, so one status flip anywhere reshuffles it and a
        // plain index clamp would drift the highlight onto whichever worktree now
        // sits in that slot — while the embedded terminal stays on the old one.
        // A nil anchor (selected row gone) falls back to the clamp.
        let anchor = overviewSelectedId.isEmpty
            ? nil
            : overviewView.orderedRows.firstIndex(where: { $0.id == overviewSelectedId })
        let effect = overviewFocus.rowsDidChange(
            worktreeCount: overviewView.orderedRows.count,
            worktreeAnchor: anchor
        )
        // No row is not the same as gone. While the "+" form holds the render,
        // `orderedRows` predates the worktree the form just created and
        // selected; clamping then put the highlight back on whichever old row
        // sat at that index while the terminal showed the new one.
        if anchor == nil, agents.contains(where: { $0.id == overviewSelectedId }) { return }
        // Refresh highlights only — a data refresh must not re-trigger terminal
        // embeds or focus moves.
        switch effect {
        case .previewWorktree(let i):
            if let row = overviewView.orderedRows[safeIndex: i], row.id != overviewSelectedId {
                overviewSelectedId = row.id
                overviewView.selectedId = row.id
            }
        default:
            break
        }
    }

}

// MARK: - Dashboard Root View (resolves bg color via updateLayer)

private class DashboardRootView: NSView {
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        // Chrome owns the glass sidebar + opaque terminal. Keep the dashboard
        // root fully clear so vibrancy isn't covered by a solid panel fill.
        layer?.backgroundColor = NSColor.clear.cgColor
    }
}

extension DashboardViewController {


    // MARK: - Center Overlay

    /// Shows a full-cover overlay over the center terminal panel — Settings,
    /// the one thing still shown this way (files, changes, pages and PRs open
    /// in the Browser column).
    /// Title is shown in the chrome `TerminalHeaderView` (not a second overlay header).
    /// Any existing overlay is removed first.
    @discardableResult
    func showCenterOverlay(
        _ content: NSView,
        title: String,
        onDismiss: (() -> Void)? = nil
    ) -> CenterOverlayView {
        dismissCenterOverlay()

        let overlay = CenterOverlayView(content: content) { [weak self] in
            self?.dismissCenterOverlay()
        }
        overlay.translatesAutoresizingMaskIntoConstraints = false
        leftRightFocusPanel.addSubview(overlay)

        NSLayoutConstraint.activate([
            overlay.topAnchor.constraint(equalTo: leftRightFocusPanel.topAnchor),
            overlay.leadingAnchor.constraint(equalTo: leftRightFocusPanel.leadingAnchor),
            overlay.trailingAnchor.constraint(equalTo: leftRightFocusPanel.trailingAnchor),
            overlay.bottomAnchor.constraint(equalTo: leftRightFocusPanel.bottomAnchor),
        ])

        centerOverlay = overlay
        centerOverlayOnDismiss = onDismiss
        onCenterOverlayTitleChange?(title)
        overlay.window?.makeFirstResponder(overlay)
        return overlay
    }

    /// Removes the center overlay and restores first responder to the active terminal pane.
    func dismissCenterOverlay() {
        guard let overlay = centerOverlay else { return }
        centerOverlay = nil
        let onDismiss = centerOverlayOnDismiss
        centerOverlayOnDismiss = nil
        onDismiss?()
        onCenterOverlayTitleChange?(nil)
        // Pull out of the hierarchy immediately so the click feels instant;
        // CodeEdit/SwiftUI teardown is deferred to the next turn.
        overlay.removeFromSuperview()

        DispatchQueue.main.async { [weak self, overlay] in
            _ = overlay // release after this runloop turn
            self?.focusActiveTerminal()
        }
    }

    /// The keyboard to the selected worktree's focused pane.
    func focusActiveTerminal() {
        guard let container = activeSplitContainer, let tree = container.tree else { return }
        let focusedId = tree.focusedId
        if let leaf = tree.allLeaves.first(where: { $0.id == focusedId }),
           let termView = container.surfaceViews[leaf.stationId] {
            view.window?.makeFirstResponder(termView)
        }
    }
}


// MARK: - Browser and pane tabs

extension DashboardViewController {

    // MARK: Browser

    /// Open a file or a change in the worktree's Browser — a tab right of the
    /// one on screen, or the one it already has — showing the Browser if it
    /// was off screen, and handing it the keyboard.
    func openInBrowser(_ item: BrowserPaneView.Item) {
        guard let wt = activeContextPath else { return }
        dismissCenterOverlay()
        let pane = browserPane(for: wt)
        syncBrowserToSelection()
        pane.open(item)
        onRequestShowBrowser?()
        DispatchQueue.main.async { pane.focusContent() }
    }

    /// Something an agent asked to show (`seahelm canvas open`): a tab in the
    /// Browser of the worktree the file is in — the deepest one the fleet
    /// shows. It never takes the keyboard and never changes the selection;
    /// `onScreen` says whether that worktree's Browser is the one in the
    /// column. Nil when no worktree here holds the file.
    func openForAgent(_ item: BrowserPaneView.Item) -> (worktree: String, onScreen: Bool)? {
        guard case .file(let path) = item,
              let wt = Self.worktree(holding: path, among: agents.map(\.worktreePath)) else { return nil }
        let pane = browserPane(for: wt)
        pane.open(item)
        let onScreen = wt == currentWorktreePath
        if onScreen { syncBrowserToSelection() }
        return (wt, onScreen)
    }

    static func worktree(holding path: String, among worktrees: [String]) -> String? {
        worktrees
            .filter { path.hasPrefix($0.hasSuffix("/") ? $0 : $0 + "/") }
            .max { $0.count < $1.count }
    }

    /// A web page from the terminal (a local link) in the selected worktree's
    /// Browser — the panes on screen are that worktree's. False with no
    /// worktree selected: the system browser takes it.
    var canOpenWebInBrowser: Bool { activeContextPath != nil }

    @discardableResult
    func openWebInBrowser(_ url: URL) -> Bool {
        guard activeContextPath != nil else { return false }
        openInBrowser(.web(url))
        return true
    }

    private func browserPane(for wt: String) -> BrowserPaneView {
        if let pane = browserPanes[wt] { return pane }
        let pane = BrowserPaneView()
        pane.worktreePath = wt
        if let kept = browserTabStore.state(for: wt) { pane.restore(kept) }
        pane.onTabsChange = { [weak self, weak pane] in
            guard let self, let pane else { return }
            self.browserTabStore.set(pane.persistedState, for: wt)
            guard self.browserPanes[self.shownBrowserPath ?? ""] === pane else { return }
            self.refreshBrowserTabs()
        }
        pane.onLastTabClosed = { [weak self, weak pane] in
            guard let self, let pane, self.browserPanes[self.shownBrowserPath ?? ""] === pane else { return }
            self.onRequestHideBrowser?()
        }
        browserPanes[wt] = pane
        return pane
    }

    /// Put the selected worktree's Browser in the column and its tabs in the
    /// header.
    func syncBrowserToSelection() {
        let path = activeContextPath
        let worktreeChanged = path != shownBrowserPath
        if worktreeChanged || browserHostView.subviews.isEmpty {
            shownBrowserPath = path
            browserHostView.subviews.forEach { $0.removeFromSuperview() }
            if let path {
                let pane = browserPane(for: path)
                pane.translatesAutoresizingMaskIntoConstraints = false
                browserHostView.addSubview(pane)
                NSLayoutConstraint.activate([
                    pane.topAnchor.constraint(equalTo: browserHostView.topAnchor),
                    pane.leadingAnchor.constraint(equalTo: browserHostView.leadingAnchor),
                    pane.trailingAnchor.constraint(equalTo: browserHostView.trailingAnchor),
                    pane.bottomAnchor.constraint(equalTo: browserHostView.bottomAnchor),
                ])
            }
        }
        refreshBrowserTabs()
        if worktreeChanged { onSelectedBrowserVisibility?(selectedBrowserVisible) }
    }

    /// Whether the Browser column is shown for the selected worktree — each
    /// worktree keeps its own; one never toggled has it hidden.
    var selectedBrowserVisible: Bool {
        activeContextPath.map(browserTabStore.isVisible) ?? false
    }

    /// The user showed or hid the docked column: the selected worktree keeps it.
    func recordBrowserVisible(_ visible: Bool) {
        guard let wt = activeContextPath else { return }
        browserTabStore.setVisible(visible, for: wt)
    }

    /// Forget the Browsers of worktrees that are gone from disk.
    private func pruneBrowserPanes() {
        let live = Set(agents.map(\.worktreePath))
        // Only a worktree gone from disk loses its Browser. One that merely
        // left the list — its last pane closed, the fleet still loading —
        // keeps it, unsaved edits and open pages included.
        for path in browserPanes.keys where path != FirstMatePane.directory && !live.contains(path) && BrowserTabStore.isGone(path) {
            browserPanes.removeValue(forKey: path)
            if shownBrowserPath == path {
                shownBrowserPath = nil
                browserHostView.subviews.forEach { $0.removeFromSuperview() }
            }
        }
    }

    private func refreshBrowserTabs() {
        guard let header = browserHeaderProvider?() else { return }
        if !browserHeaderWired {
            browserHeaderWired = true
            header.tabStrip.onSelect = { [weak self] key in
                guard let self, let pane = self.shownBrowserPane else { return }
                pane.select(key)
                pane.focusContent()
            }
            header.tabStrip.onClose = { [weak self] key in
                self?.shownBrowserPane?.close(key)
            }
            header.onNewTab = { [weak self] in
                guard let self, let wt = self.activeContextPath else { return }
                self.syncBrowserToSelection()
                self.browserPane(for: wt).openNewTab()
            }
        }
        let pane = shownBrowserPane
        header.apply(items: pane?.stripItems ?? [], selectedId: pane?.activeKey)
    }

    private var shownBrowserPane: BrowserPaneView? {
        shownBrowserPath.flatMap { browserPanes[$0] }
    }

    /// ⌘W with the keyboard in the Browser closes its tab on screen; with no
    /// tab open it closes nothing (never a terminal pane behind it). False
    /// when the keyboard is elsewhere.
    func closeFocusedBrowserTab() -> Bool {
        guard isBrowserVisible, let responder = view.window?.firstResponder as? NSView,
              responder.isDescendant(of: browserHostView) else { return false }
        shownBrowserPane?.closeActive()
        return true
    }

    // MARK: Pane tabs (compact)

    /// The focused pane is the tab on show. Focus moves without going through the
    /// strip — a split focuses its new pane, a fleet pane row or `seahelm pane
    /// focus` sets `focusedId` — and preferring the old zoom there put focus back
    /// on the previous tab while the keyboard went to a pane nobody could see.
    private func applyZoomToFocusedLeaf() {
        guard let split = activeSplitContainer, let tree = split.tree else { return }
        let panes = tree.paneIds
        let id: String
        if panes.contains(tree.focusedId) {
            id = tree.focusedId
        } else if let zoomed = split.zoomedLeafId, panes.contains(zoomed) {
            id = zoomed
        } else if let first = panes.first {
            id = first
        } else {
            return
        }
        tree.focusedId = id
        split.setZoom(leafId: id, on: true)
    }

    private func selectPaneTab(_ paneId: String) {
        guard let split = activeSplitContainer, let tree = split.tree,
              tree.paneIds.contains(paneId) else { return }
        tree.focusedId = paneId
        split.setZoom(leafId: paneId, on: true)
        refreshPaneTabs()
        focusZoomedLeaf()
    }

    func cyclePaneTab(forward: Bool) {
        guard let split = activeSplitContainer, let tree = split.tree else { return }
        let panes = tree.paneIds
        guard !panes.isEmpty else { return }
        let current = split.zoomedLeafId ?? tree.focusedId
        let idx = panes.firstIndex(of: current) ?? 0
        selectPaneTab(panes[(idx + (forward ? 1 : panes.count - 1)) % panes.count])
    }

    private func focusZoomedLeaf() {
        guard let split = activeSplitContainer, let tree = split.tree else { return }
        let id = split.zoomedLeafId ?? tree.focusedId
        guard let leaf = tree.allLeaves.first(where: { $0.id == id }),
              let view = split.surfaceViews[leaf.stationId] else { return }
        view.window?.makeFirstResponder(view)
        DispatchQueue.main.async {
            if !(view.window?.firstResponder is GhosttyNSView) {
                view.window?.makeFirstResponder(view)
            }
        }
    }

    private func refreshPaneTabs() {
        guard wantsPaneTabFocus, let wt = currentWorktreePath, let tree = activeSplitContainer?.tree else { return }
        let leaves = Dictionary(uniqueKeysWithValues: tree.allLeaves.map { ($0.id, $0) })
        let panes = Fleet.shared.panes(forWorktree: wt)
        let items = tree.paneIds.compactMap { id -> EditTabStripView.Item? in
            guard let leaf = leaves[id] else { return nil }
            let pane = panes.first(where: { $0.id == leaf.stationId })
            return EditTabStripView.Item(
                id: id,
                title: terminalTabTitle(leaf: leaf, worktree: wt),
                closable: false,
                badge: CoreLink.shared.handle(forSession: leaf.paneSessionKey).map { "#\($0)" },
                statusColor: pane.map { $0.status.color })
        }
        let selected = activeSplitContainer?.zoomedLeafId ?? tree.focusedId
        chromePaneStrip()?.apply(items: items, selectedId: selected)
    }

    private func terminalTabTitle(leaf: SplitNode.LeafInfo, worktree: String) -> String {
        if let pane = Fleet.shared.panes(forWorktree: worktree)
            .first(where: { $0.id == leaf.stationId }) {
            return PaneTitleResolver.title(for: pane)
        }
        return leaf.paneSessionKey
    }

    /// Status/title refresh path: keep pane tab labels current without rebuilding views.
    func refreshPaneTabsIfActive() {
        guard wantsPaneTabFocus else { return }
        refreshPaneTabs()
    }
}

// MARK: - WorktreeSidePanelDelegate

extension DashboardViewController: WorktreeSidePanelDelegate {
    func sidePanel(_ vc: WorktreeSidePanelViewController, didSelectFile path: String) {
        openFile(path: path)
        dismissCompactDrawerIfNeeded()
    }

    /// Open a file in the worktree's Browser. Used by the Files tab and
    /// by the terminal pane's "Preview" context-menu action.
    func openFile(path: String) {
        openInBrowser(.file(path: path))
    }

    // MARK: - First Mate Full Conversation Page

    func configureFirstMateChat(islandModel: IslandModel) {
        guard firstMateChatVC == nil else { return }
        let vc = FirstMateChatViewController(islandModel: islandModel)
        vc.onOpenFile = { [weak self] path in
            self?.openFirstMateFile(path: path)
        }
        vc.onToggleDocs = { [weak self] in
            self?.toggleFirstMateDocs()
        }
        vc.onClose = { [weak self] in
            self?.setFirstMateChatVisible(false)
        }
        vc.setDocsOpen(isBrowserVisible)
        firstMateChatVC = vc
    }

    func setFirstMateChatVisible(_ visible: Bool, restoreTerminalFocus: Bool = true) {
        if visible {
            guard let vc = firstMateChatVC else { return }
            if isShowingFirstMateChat {
                vc.focusComposer()
                return
            }
            dismissCenterOverlay()
            try? FileManager.default.createDirectory(
                atPath: FirstMatePane.directory,
                withIntermediateDirectories: true
            )
            isShowingFirstMateChat = true
            emptyStateView.isHidden = true
            let chatView = vc.view
            chatView.translatesAutoresizingMaskIntoConstraints = false
            if chatView.superview !== terminalHostView {
                terminalHostView.addSubview(chatView)
                NSLayoutConstraint.activate([
                    chatView.topAnchor.constraint(equalTo: terminalHostView.topAnchor),
                    chatView.leadingAnchor.constraint(equalTo: terminalHostView.leadingAnchor),
                    chatView.trailingAnchor.constraint(equalTo: terminalHostView.trailingAnchor),
                    chatView.bottomAnchor.constraint(equalTo: terminalHostView.bottomAnchor),
                ])
            }
            syncSidePanelToSelection()
            syncHoistedStrips()
            vc.setDocsOpen(isBrowserVisible)
            vc.didShow()
            onFirstMateChatModeChange?(true)
        } else {
            guard isShowingFirstMateChat else { return }
            isShowingFirstMateChat = false
            firstMateChatVC?.view.removeFromSuperview()
            if agents.isEmpty {
                emptyStateView.isHidden = false
                terminalHostView.addSubview(emptyStateView)
            }
            syncSidePanelToSelection()
            syncHoistedStrips()
            onFirstMateChatModeChange?(false)
            if restoreTerminalFocus {
                focusActiveTerminal()
            }
        }
    }

    func focusFirstMateChatComposer() {
        firstMateChatVC?.focusComposer()
    }

    private func openFirstMateFile(path: String) {
        let dir = FirstMatePane.directory
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let pane = browserPane(for: dir)
        syncBrowserToSelection()
        pane.open(.file(path: path))
        onRequestShowBrowser?()
    }

    private func toggleFirstMateDocs() {
        if isBrowserVisible {
            onRequestHideBrowser?()
            return
        }
        let dir = FirstMatePane.directory
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let pane = browserPane(for: dir)
        if pane.stripItems.isEmpty {
            let docs = FirstMateMarkdownFiles.list(in: dir)
            if let first = docs.first {
                pane.open(.file(path: (dir as NSString).appendingPathComponent(first)))
            } else if FileManager.default.fileExists(atPath: FirstMatePane.standingOrdersPath) {
                pane.open(.file(path: FirstMatePane.standingOrdersPath))
            }
        }
        syncBrowserToSelection()
        onRequestShowBrowser?()
    }

}
