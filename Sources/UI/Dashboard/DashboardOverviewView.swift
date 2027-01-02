import AppKit
import QuartzCore

// MARK: - Dashboard overview (spread First Mate fleet page)

private final class FlippedStackView: NSStackView {
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
}

/// NSScrollView that never steals keyboard focus from the terminal.
private final class NonFirstResponderScrollView: NSScrollView {
    override var acceptsFirstResponder: Bool { false }
}

/// A fleet row that paints a pointer-hover tint.
///
/// Hover is owned by the list, not by the row's own tracking area. AppKit pairs
/// `mouseEntered` / `mouseExited` off pointer *movement*: scrolling the fleet
/// under a stationary cursor delivers an enter for every row that slides beneath
/// the pointer and no matching exit, so each one it passed stayed tinted and the
/// list read as a dozen rows selected at once. Routing both edges through the
/// list keeps at most one row lit no matter which events AppKit drops.
private protocol FleetHoverRow: NSView {
    func setHovered(_ hovered: Bool)
}

/// Full-width fleet overview: every worktree as a row grouped by the chosen mode,
/// with a shortcut cheat-strip along the bottom. This is the landing surface (the
/// "spread First Mate"); clicking a row drills into that worktree. Commands and
/// pending orders live in the island, not here.
final class DashboardOverviewView: NSView {

    /// Resolves a worktree's current-pane title for order cards.
    var currentPaneTitleProvider: ((String) -> String?)?
    var onSelectWorktree: ((String) -> Void)?
    /// A pane row was clicked in the expanded "Group by Pane" mode. Args:
    /// the pane's worktree path and its Station id.
    var onSelectPane: ((String, String) -> Void)?
    var onDeleteWorktree: ((String) -> Void)?
    /// Row context menu → Label. Args: the worktree path and the chosen colour,
    /// nil for "None".
    var onSetLabel: ((String, SessionLabel?) -> Void)?
    /// The row's Return — `/return @worktree` by another route.
    var onReturnWorktree: ((String) -> Void)?
    /// Worktree paths whose Delete/Return is in flight. Survives a full list
    /// rebuild so a status poll mid-fetch does not extinguish the spinner.
    private var pendingWorktreePaths: Set<String> = []
    /// Right-click "Close Project…" on a project group header. Untracks the repo
    /// and tears down its sessions; worktrees stay on disk.
    var onCloseProject: ((String) -> Void)?
    /// Right-click "Default Base Branch" on a project group header. Args: the
    /// repo root path and the chosen branch name (`nil` resets to Auto).
    var onSetProjectBaseBranch: ((String, String?) -> Void)?
    var onGroupingChanged: (() -> Void)?
    /// The "+" on a project group header was clicked. Args: the project title,
    /// the button's rect in this view's coordinates, and this view (the popover's
    /// anchor — see `addWorktreeClicked`).
    var onAddWorktree: ((String, NSRect, NSView) -> Void)?
    /// The header "+" was clicked: add a repo via the folder picker.
    var onAddRepo: (() -> Void)?

    // Palette — accent hues stay fixed; text/line/panel adapt to light/dark so
    // the navigator stays readable on the glass sidebar in both appearances.
    private static let line = NSColor(name: nil) { appearance in
        appearance.isDark
            ? NSColor(srgbRed: 150/255, green: 215/255, blue: 225/255, alpha: 0.10)
            : NSColor(srgbRed: 0x1f/255, green: 0x23/255, blue: 0x2b/255, alpha: 0.10)
    }
    // Dynamic: the raw #1fc8da cyan is unreadable as label ink on the light
    // panel (ORDERS header, `/` trigger glyph).
    private static let sea: NSColor = SemanticColors.accent
    fileprivate static let ink: NSColor = SemanticColors.text
    fileprivate static let inkDim: NSColor = SemanticColors.muted
    fileprivate static let inkFaint: NSColor = SemanticColors.subtle
    fileprivate static let red        = NSColor(srgbRed: 0xe0/255, green: 0x7a/255, blue: 0x6a/255, alpha: 1)
    fileprivate static let emerald    = NSColor(srgbRed: 0x5f/255, green: 0xb8/255, blue: 0x7a/255, alpha: 1)
    /// GitHub's own colour for a merged PR.
    fileprivate static let violet     = NSColor(srgbRed: 0xa3/255, green: 0x71/255, blue: 0xf7/255, alpha: 1)
    /// A worktree that is ready to clean up has nothing left to ship, so what
    /// remains is Delete — the mark says so.
    static let cleanupSymbolName = "trash"

    /// `#12 ✓ approved`: the number, then CI as a mark (✓ passing, ✕ failing,
    /// ● running), then review only when it decides something. A PR that is
    /// no longer open says what became of it instead.
    static func prAttributed(_ pr: WorktreePRStatus?) -> NSAttributedString {
        guard let pr else { return NSAttributedString() }
        let font = RowView.gitFont
        let result = NSMutableAttributedString()
        func append(_ s: String, _ color: NSColor) {
            result.append(NSAttributedString(string: s, attributes: [.font: font, .foregroundColor: color]))
        }
        switch pr.state {
        case .merged:
            append("#\(pr.number) merged", DashboardOverviewView.violet)
            return result
        case .closed:
            append("#\(pr.number) closed", DashboardOverviewView.inkFaint)
            return result
        case .draft:
            append("#\(pr.number) draft", DashboardOverviewView.inkFaint)
        case .open:
            append("#\(pr.number)", DashboardOverviewView.inkDim)
        }
        switch pr.checks {
        case .passing: append(" \u{2713}", DashboardOverviewView.emerald)
        case .failing: append(" \u{2715}", DashboardOverviewView.red)
        case .pending: append(" \u{25CF}", SemanticColors.attention)
        case nil: break
        }
        switch pr.review {
        case .approved: append(" approved", DashboardOverviewView.emerald)
        case .changesRequested: append(" changes", DashboardOverviewView.red)
        case .reviewRequired, nil: break
        }
        return result
    }


    private let headerTitle = NSTextField(labelWithString: "Fleet")
    private let headerSub = NSTextField(labelWithString: "")
    private let groupingButton = NSButton()
    private let addRepoButton = NSButton()
    private let groupingMenu = NSMenu()
    private let headerLine = NSView()
    private let scroll = NonFirstResponderScrollView()
    private let stack = FlippedStackView()
    /// Empty fleet only: the "Add project" tile, centred over the scroll.
    private let addProjectTile = AddProjectRowView()

    // Bottom shortcut cheat-strip (replaced the composer).

    private let groupingPreference: WorktreeGroupingPreference
    private let now: () -> Date
    private var groupingMode: WorktreeGroupingMode
    private var latestPanes: [WorktreeRowInfo] = []
    private var rowViewsByID: [String: RowView] = [:]
    private var renderedGroupTitles: [String] = []
    /// Project title per "add worktree" button, indexed by the button's tag —
    /// rebuilt with the rows on every render.
    private var addWorktreeProjects: [String] = []
    /// Tag → project for the close-project buttons, rebuilt on every full render.
    private var projectMenuTargets: [(project: String, repoPath: String?)] = []
    /// Seam, so a test can describe a fleet with an integration checkout
    /// without writing into the user's real config directory. Existing
    /// checkouts are still recognised (sorted, left out of status / time
    /// groupings); nothing here runs integration.
    private let isIntegrationWorktree: (String) -> Bool
    private static let addWorktreeButtonIdentifier = NSUserInterfaceItemIdentifier("seahelm.addWorktree")
    private static let closeProjectButtonIdentifier = NSUserInterfaceItemIdentifier("seahelm.closeProject")
    private var revealedRowID: String?
    /// The one row currently painting the hover tint, if any.
    private weak var hoveredRow: FleetHoverRow?
    private var paneRowViewsByStationID: [String: PaneRowView] = [:]
    private var lastStructureSignature: String?
    private var fullRenderCount = 0
    #if DEBUG
    private var incrementalUpdateCount = 0
    private var fullRenderTotalDurationMs: Double = 0
    private var incrementalTotalDurationMs: Double = 0
    private var lastTelemetryLogAt = Date.distantPast
    #endif

    override init(frame frameRect: NSRect) {
        let preference = WorktreeGroupingPreference(defaults: .standard)
        groupingPreference = preference
        now = Date.init
        isIntegrationWorktree = { IntegrationWorktreeStore.shared.isIntegrationWorktree($0) }
        groupingMode = preference.load()
        super.init(frame: frameRect)
        setup()
    }
    required init?(coder: NSCoder) {
        let preference = WorktreeGroupingPreference(defaults: .standard)
        groupingPreference = preference
        now = Date.init
        isIntegrationWorktree = { IntegrationWorktreeStore.shared.isIntegrationWorktree($0) }
        groupingMode = preference.load()
        super.init(coder: coder)
        setup()
    }

    init(
        frame frameRect: NSRect,
        defaults: UserDefaults,
        now: @escaping () -> Date,
        isIntegrationWorktree: @escaping (String) -> Bool = { IntegrationWorktreeStore.shared.isIntegrationWorktree($0) }
    ) {
        let preference = WorktreeGroupingPreference(defaults: defaults)
        groupingPreference = preference
        self.now = now
        self.isIntegrationWorktree = isIntegrationWorktree
        groupingMode = preference.load()
        super.init(frame: frameRect)
        setup()
    }


    private func setup() {
        wantsLayer = true
        // Clear so WindowChromeController's sidebar vibrancy shows through.
        layer?.backgroundColor = NSColor.clear.cgColor

        // --- Header: ◍ First mate   N worktrees · M running  (border-bottom) ---
        let headerIcon = NSTextField(labelWithString: "◍")
        headerIcon.font = AppFont.mono(size: 13)
        headerIcon.textColor = Self.sea
        headerTitle.stringValue = "Fleet"
        headerTitle.font = AppFont.mono(size: 12.5, weight: .bold)
        headerTitle.textColor = Self.ink
        headerSub.font = AppFont.mono(size: 11)
        headerSub.textColor = Self.inkFaint
        configureGroupingMenu()
        configureAddRepoButton()
        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        spacer.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let headerRow = NSStackView(views: [headerIcon, headerTitle, headerSub, spacer,
                                            addRepoButton, groupingButton])
        headerRow.orientation = .horizontal
        headerRow.spacing = 10
        headerRow.alignment = .centerY
        headerRow.translatesAutoresizingMaskIntoConstraints = false
        addSubview(headerRow)
        headerLine.wantsLayer = true
        headerLine.translatesAutoresizingMaskIntoConstraints = false
        addSubview(headerLine)

        // --- Fleet scroll ---
        stack.orientation = .vertical
        stack.spacing = 2
        stack.alignment = .leading
        stack.edgeInsets = NSEdgeInsets(top: 2, left: 0, bottom: 12, right: 0)
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroll.hasVerticalScroller = true
        scroll.scrollerStyle = .overlay
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = stack
        scroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(fleetDidScroll),
                                               name: NSView.boundsDidChangeNotification,
                                               object: scroll.contentView)
        addSubview(scroll)

        addProjectTile.translatesAutoresizingMaskIntoConstraints = false
        addProjectTile.isHidden = true
        addProjectTile.onTap = { [weak self] in self?.onAddRepo?() }
        addProjectTile.onHoverChanged = { [weak self] row, entered in
            self?.rowHoverChanged(row, entered: entered)
        }
        addSubview(addProjectTile)

        NSLayoutConstraint.activate([
            headerRow.topAnchor.constraint(equalTo: topAnchor, constant: 13),
            headerRow.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 15),
            headerRow.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -15),

            headerLine.topAnchor.constraint(equalTo: headerRow.bottomAnchor, constant: 11),
            headerLine.leadingAnchor.constraint(equalTo: leadingAnchor),
            headerLine.trailingAnchor.constraint(equalTo: trailingAnchor),
            headerLine.heightAnchor.constraint(equalToConstant: 1),

            scroll.topAnchor.constraint(equalTo: headerLine.bottomAnchor, constant: 14),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),

            stack.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),

            addProjectTile.centerXAnchor.constraint(equalTo: scroll.centerXAnchor),
            // A touch above true centre, where the eye lands.
            addProjectTile.centerYAnchor.constraint(equalTo: scroll.centerYAnchor, constant: -24),
            addProjectTile.widthAnchor.constraint(lessThanOrEqualTo: scroll.widthAnchor, constant: -30),
        ])
        let tileWidth = addProjectTile.widthAnchor.constraint(equalToConstant: 200)
        tileWidth.priority = .defaultHigh
        tileWidth.isActive = true
    }

    /// Header: add a whole repo via the folder picker.
    ///
    /// Deliberately *not* a bare "+" — the per-project group headers already use
    /// that for "add one worktree inside this project", and two identical glyphs on
    /// one screen made the two scopes indistinguishable. `folder.badge.plus` says
    /// "pick a folder", which is literally what this opens, and matches the
    /// empty-state add-project button.
    private func configureAddRepoButton() {
        addRepoButton.isBordered = false
        if let image = NSImage(systemSymbolName: "folder.badge.plus", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 13, weight: .medium)) {
            addRepoButton.image = image
            addRepoButton.title = ""
            addRepoButton.imagePosition = .imageOnly
        } else {
            addRepoButton.title = "+"
            addRepoButton.font = AppFont.mono(size: 13)
        }
        addRepoButton.contentTintColor = Self.inkDim
        addRepoButton.refusesFirstResponder = true
        addRepoButton.toolTip = "Add project"
        addRepoButton.setAccessibilityLabel("Add project")
        addRepoButton.setAccessibilityIdentifier("dashboard.addRepoButton")
        addRepoButton.target = self
        addRepoButton.action = #selector(addRepoClicked)
    }

    @objc private func addRepoClicked() { onAddRepo?() }

    private func configureGroupingMenu() {
        groupingButton.isBordered = false
        let groupingImage = NSImage(systemSymbolName: "rectangle.3.group", accessibilityDescription: nil)
        groupingButton.image = groupingImage?.withSymbolConfiguration(.init(pointSize: 13, weight: .medium))
        groupingButton.contentTintColor = Self.inkDim
        if groupingButton.image == nil {
            groupingButton.title = "☷"
            groupingButton.font = AppFont.mono(size: 13)
        } else {
            groupingButton.title = ""
            groupingButton.imagePosition = .imageOnly
        }
        groupingButton.refusesFirstResponder = true
        groupingButton.target = self
        groupingButton.action = #selector(showGroupingMenu(_:))

        let entries: [(WorktreeGroupingMode, String)] = [
            (.repository, "Group by Project"),
            (.status, "Group by Status"),
            (.activityTime, "Group by Time"),
            (.pane, "Expand All Panes"),
        ]
        for (mode, title) in entries {
            let item = NSMenuItem(title: title, action: #selector(selectGroupingMode(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = mode.rawValue
            groupingMenu.addItem(item)
        }
        refreshGroupingMenuPresentation()
    }

    @objc private func showGroupingMenu(_ sender: NSButton) {
        groupingMenu.popUp(positioning: nil,
                           at: NSPoint(x: 0, y: sender.bounds.maxY + 4),
                           in: sender)
    }

    @objc private func selectGroupingMode(_ sender: NSMenuItem) {
        guard let rawValue = sender.representedObject as? String,
              let mode = WorktreeGroupingMode(rawValue: rawValue) else { return }
        applyGroupingMode(mode)
    }

    private func applyGroupingMode(_ mode: WorktreeGroupingMode) {
        groupingMode = mode
        groupingPreference.save(mode)
        refreshGroupingMenuPresentation()
        render(latestPanes, revealSelection: true)
        onGroupingChanged?()
    }

    private func refreshGroupingMenuPresentation() {
        for item in groupingMenu.items {
            item.state = (item.representedObject as? String) == groupingMode.rawValue ? .on : .off
        }
        let description: String
        switch groupingMode {
        case .repository: description = "Group worktrees by project"
        case .status: description = "Group worktrees by status"
        case .activityTime: description = "Group worktrees by time"
        case .pane: description = "Expand worktrees into panes"
        }
        groupingButton.toolTip = description
        groupingButton.setAccessibilityLabel(description)
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshChromeColors()
    }

    deinit { NotificationCenter.default.removeObserver(self) }

    // MARK: - Hover

    @objc private func fleetDidScroll() { refreshHoverForPointer() }

    /// A row reported a tracking-area edge. Enters win outright; an exit only
    /// counts for the row the list still believes is lit, so a stale exit
    /// arriving after the pointer already moved on can't blank the new row.
    private func rowHoverChanged(_ row: FleetHoverRow, entered: Bool) {
        if entered {
            setHoveredRow(row)
        } else if hoveredRow === row {
            setHoveredRow(nil)
        }
    }

    private func setHoveredRow(_ row: FleetHoverRow?) {
        guard hoveredRow !== row else { return }
        hoveredRow?.setHovered(false)
        hoveredRow = row
        row?.setHovered(true)
    }

    /// Re-resolve the hovered row from where the pointer actually is.
    ///
    /// Scrolling moves rows under a still cursor, which AppKit reports as a run
    /// of enters with no exits — so the fleet asks the pointer instead of
    /// trusting the events every time the content offset changes.
    private func refreshHoverForPointer() {
        guard let window, window.isKeyWindow else { setHoveredRow(nil); return }
        let point = scroll.contentView.convert(window.mouseLocationOutsideOfEventStream, from: nil)
        guard scroll.contentView.bounds.contains(point) else { setHoveredRow(nil); return }
        var hit = stack.hitTest(point)
        while let view = hit, !(view is FleetHoverRow) { hit = view.superview }
        setHoveredRow(hit as? FleetHoverRow)
    }

    /// Layer `CGColor`s don't auto-track dynamic `NSColor`s — re-resolve on appearance flips.
    private func refreshChromeColors() {
        layer?.backgroundColor = NSColor.clear.cgColor
        headerLine.layer?.backgroundColor = resolvedCGColor(Self.line)
        headerTitle.textColor = Self.ink
        headerSub.textColor = Self.inkFaint
    }

    /// Worktrees in display (grouped) order — the sequence keyboard nav walks.
    private(set) var orderedRows: [(id: String, path: String)] = []
    /// Indices into `orderedRows` where each rendered group starts — the boundaries
    /// `{` / `}` jump between. Pane rows never enter `orderedRows`, so cruising
    /// stays at worktree level in `.pane` mode too.

    /// Holds the row rebuild while an anchored form (the "+" create popover) is
    /// open, so the list doesn't churn under it on every 2s status poll. Data
    /// still lands; it just paints when the form goes away.
    var isRenderPaused = false {
        didSet {
            guard oldValue, !isRenderPaused else { return }
            render(latestPanes, revealSelection: false)
        }
    }

    /// `changedWorktreePath` names the only worktree whose status moved, when
    /// the caller knows. An incremental pass then touches that row alone instead
    /// of reassigning every label on every row — the rest of the list is
    /// unchanged by definition, and rewriting it was most of what pinned the
    /// main thread. Leave it nil to refresh all rows.
    func update(_ panes: [WorktreeRowInfo], changedWorktreePath: String? = nil) {
        latestPanes = panes
        guard !isRenderPaused else { return }
        render(panes, revealSelection: false, changedWorktreePath: changedWorktreePath)
    }

    private func render(_ panes: [WorktreeRowInfo], revealSelection: Bool, changedWorktreePath: String? = nil) {
        let running = panes.filter { $0.rolledUpStatus == .running }.count
        // Tight enough to survive the 300pt docked column next to two buttons:
        // total count, then only the running slice.
        headerSub.stringValue = running > 0 ? "\(panes.count) · \(running) running" : "\(panes.count)"

        let panesByPath = Dictionary(panes.map { ($0.worktreePath, $0) }, uniquingKeysWith: { first, _ in first })
        let groupingItems = panes.map {
            $0.groupingItem(
                creationDate: Self.creationDate($0.worktreePath),
                isIntegration: isIntegrationWorktree($0.worktreePath)
            )
        }
        let groups = WorktreeGrouping.groups(groupingItems, mode: groupingMode, now: now())

        // A mode switch is an explicit navigation action. If its previous
        // identity is stale, land on the first row in the new ordering before
        // constructing rows so the resolved selection is highlighted and can be
        // revealed. Ordinary data refreshes intentionally preserve stale/empty
        // selection without moving the user's focus.
        if revealSelection, !selectedId.isEmpty,
           !groups.contains(where: { group in group.items.contains(where: { $0.id == selectedId }) }) {
            selectedId = groups.first?.items.first?.id ?? ""
        }

        let structureSignature = Self.structureSignature(for: groups, panesByPath: panesByPath, groupingMode: groupingMode)
        if !revealSelection, structureSignature == lastStructureSignature {
            #if DEBUG
            let start = DispatchTime.now().uptimeNanoseconds
            #endif
            applyIncrementalUpdates(groups: groups, panesByPath: panesByPath,
                                    changedWorktreePath: changedWorktreePath)
            #if DEBUG
            recordTelemetry(kind: "incremental",
                            elapsedMs: elapsedMilliseconds(since: start),
                            rowCount: orderedRows.count)
            #endif
            return
        }

        #if DEBUG
        let start = DispatchTime.now().uptimeNanoseconds
        #endif
        fullRenderCount += 1
        lastStructureSignature = structureSignature
        setHoveredRow(nil)
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        orderedRows = []
        rowViewsByID = [:]
        paneRowViewsByStationID = [:]
        renderedGroupTitles = []
        addWorktreeProjects = []
        projectMenuTargets = []
        revealedRowID = nil

        for (groupIndex, group) in groups.enumerated() {
            renderedGroupTitles.append(group.title)
            let header = makeGroupHeader(group: group, topGap: groupIndex == 0 ? 0 : 13)
            stack.addArrangedSubview(header)
            pin(header)
            let rowsBox = NSStackView()
            rowsBox.orientation = .vertical
            rowsBox.spacing = 4
            rowsBox.alignment = .leading
            rowsBox.translatesAutoresizingMaskIntoConstraints = false
            for groupedItem in group.items {
                guard let pane = panesByPath[groupedItem.path] else { continue }
                let row = RowView(pane: pane,
                                  status: groupedItem.status,
                                  selected: groupedItem.id == selectedId,
                                  showsRepository: groupingMode != .repository,
                                  isIntegration: groupedItem.isIntegration)
                row.onTap = { [weak self] path in self?.onSelectWorktree?(path) }
                row.onDelete = { [weak self] path in self?.onDeleteWorktree?(path) }
                row.onSetLabel = { [weak self] path, label in self?.onSetLabel?(path, label) }
                row.onReturn = { [weak self] path in self?.onReturnWorktree?(path) }
                row.onHoverChanged = { [weak self] row, entered in
                    self?.rowHoverChanged(row, entered: entered)
                }
                row.setPending(pendingWorktreePaths.contains(pane.worktreePath))
                rowsBox.addArrangedSubview(row)
                row.widthAnchor.constraint(equalTo: rowsBox.widthAnchor).isActive = true
                orderedRows.append((groupedItem.id, groupedItem.path))
                rowViewsByID[groupedItem.id] = row

                // Fully-expanded third level: one clickable row per pane. A
                // single-pane worktree is already represented by its own row, so
                // expanding it would just duplicate — only expand 2+ panes.
                if groupingMode == .pane, pane.panes.count > 1 {
                    // `paneInfo`, not `pane`: the enclosing `pane` is the
                    // worktree row that owns these, and shadowing it here loses
                    // the worktree path the child row needs.
                    for paneInfo in pane.panes {
                        let paneRow = PaneRowView(pane: paneInfo, worktreePath: pane.worktreePath)
                        paneRow.onTap = { [weak self] worktreePath, stationId in
                            self?.onSelectPane?(worktreePath, stationId)
                        }
                        paneRow.onHoverChanged = { [weak self] row, entered in
                            self?.rowHoverChanged(row, entered: entered)
                        }
                        rowsBox.addArrangedSubview(paneRow)
                        paneRow.widthAnchor.constraint(equalTo: rowsBox.widthAnchor).isActive = true
                        paneRowViewsByStationID[paneInfo.stationId] = paneRow
                    }
                }
            }
            stack.addArrangedSubview(rowsBox)
            pin(rowsBox)
        }

        // An empty fleet is a first launch (or the last project closed): the one
        // thing to do is add a project, so the list says exactly that.
        // The tile sits over the scroll, centred in it, rather than in the stack.
        addProjectTile.isHidden = !groups.isEmpty

        if revealSelection, let selectedRow = rowViewsByID[selectedId] {
            layoutSubtreeIfNeeded()
            selectedRow.scrollToVisible(selectedRow.bounds)
            revealedRowID = selectedId
        }
        // Drop pending marks for rows that left the fleet (deleted mid-fetch).
        pendingWorktreePaths = pendingWorktreePaths.intersection(Set(panesByPath.keys))
        #if DEBUG
        recordTelemetry(kind: "full",
                        elapsedMs: elapsedMilliseconds(since: start),
                        rowCount: orderedRows.count)
        #endif
    }

    private static func structureSignature(
        for groups: [WorktreeGroup],
        panesByPath: [String: WorktreeRowInfo],
        groupingMode: WorktreeGroupingMode
    ) -> String {
        groups.map { group in
            let rows = group.items.map { item in
                let paneIDs: [String]
                if groupingMode == .pane, let pane = panesByPath[item.path], pane.panes.count > 1 {
                    paneIDs = pane.panes.map(\.stationId)
                } else {
                    paneIDs = []
                }
                return "\(item.id){\(paneIDs.joined(separator: ","))}"
            }
            let baseTag: String
            if case .repository = group.id,
               let mainPath = group.items.first(where: \.isMainWorktree)?.path {
                baseTag = ProjectBaseBranchStore.shared.configuredBase(forMainRepo: mainPath) ?? ""
            } else {
                baseTag = ""
            }
            return "\(String(describing: group.id))|\(group.title)|\(baseTag)|\(rows.joined(separator: ";"))"
        }.joined(separator: "||")
    }

    private func applyIncrementalUpdates(
        groups: [WorktreeGroup],
        panesByPath: [String: WorktreeRowInfo],
        changedWorktreePath: String? = nil
    ) {
        orderedRows = groups.flatMap { group in group.items.map { ($0.id, $0.path) } }
        renderedGroupTitles = groups.map(\.title)

        for group in groups {
            for item in group.items {
                // One worktree's status edge leaves every other row identical:
                // skipping them is skipping a label reassignment (and the
                // layout invalidation behind it) per field per row.
                if let changedWorktreePath, item.path != changedWorktreePath { continue }
                guard let pane = panesByPath[item.path] else { continue }
                if let row = rowViewsByID[item.id] {
                    row.update(pane: pane, status: item.status, selected: item.id == selectedId,
                               isIntegration: item.isIntegration)
                    row.setPending(pendingWorktreePaths.contains(pane.worktreePath))
                }
                if groupingMode == .pane, pane.panes.count > 1 {
                    for paneInfo in pane.panes {
                        paneRowViewsByStationID[paneInfo.stationId]?
                            .update(pane: paneInfo, worktreePath: pane.worktreePath)
                    }
                }
            }
        }
    }

    #if DEBUG
    private func elapsedMilliseconds(since start: UInt64) -> Double {
        Double(DispatchTime.now().uptimeNanoseconds - start) / 1_000_000.0
    }

    private func recordTelemetry(kind: String, elapsedMs: Double, rowCount: Int) {
        if kind == "full" {
            fullRenderTotalDurationMs += elapsedMs
        } else {
            incrementalUpdateCount += 1
            incrementalTotalDurationMs += elapsedMs
        }
        let now = Date()
        guard now.timeIntervalSince(lastTelemetryLogAt) >= 30 else { return }
        lastTelemetryLogAt = now
        let fullAvg = fullRenderCount > 0 ? fullRenderTotalDurationMs / Double(fullRenderCount) : 0
        let incrementalAvg = incrementalUpdateCount > 0 ? incrementalTotalDurationMs / Double(incrementalUpdateCount) : 0
        NSLog("[DashboardOverview] rows=%d full_count=%d full_avg_ms=%.2f incremental_count=%d incremental_avg_ms=%.2f last=%@ %.2fms",
              rowCount, fullRenderCount, fullAvg, incrementalUpdateCount, incrementalAvg, kind, elapsedMs)
    }
    #endif

    /// Show (or clear) the in-flight spinner on a worktree row. Assessment and
    /// delete both take wall-clock time; without this the click looks dead.
    func setWorktreePending(_ path: String, pending: Bool) {
        if pending {
            pendingWorktreePaths.insert(path)
        } else {
            pendingWorktreePaths.remove(path)
        }
        if let row = rowViewsByID[path] {
            row.setPending(pending)
            return
        }
        // Row id is the path, but a rebuild may still be keyed under a prior
        // spelling; fall back to a scan.
        for (id, row) in rowViewsByID where id == path || row.worktreePathForPending == path {
            row.setPending(pending)
        }
    }

    /// Move the highlight to `id` in place, cross-fading between the two rows and
    /// scrolling the new one into view.
    ///
    /// The `⌃⇥` path deliberately avoids `update(_:)`: a full re-render tears down
    /// every row view and builds new ones, which cannot animate and reads as the
    /// whole list flickering. Returns false when `id` has no row on screen (the
    /// list hasn't rendered, or the target is filtered out) so the caller can fall
    /// back to a plain re-render.
    @discardableResult
    func moveSelection(to id: String, animated: Bool) -> Bool {
        guard let target = rowViewsByID[id] else { return false }
        guard id != selectedId else { return true }
        rowViewsByID[selectedId]?.setSelected(false, animated: animated)
        target.setSelected(true, animated: animated)
        selectedId = id
        if animated {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = RowView.selectionFadeDuration
                context.allowsImplicitAnimation = true
                target.scrollToVisible(target.bounds)
            }
        } else {
            target.scrollToVisible(target.bounds)
        }
        revealedRowID = id
        return true
    }

    /// Worktree directory creation date, cached — the sort key inside a repo
    /// group. Missing/unreadable paths sort first (distantPast).
    private static var creationDateCache: [String: Date] = [:]
    /// Also used to build grouping items for remote clients (TabCoordinator).
    static func creationDate(_ path: String) -> Date {
        if let cached = creationDateCache[path] { return cached }
        // A stale removable mount makes `attributesOfItem` block forever; the
        // dashboard rebuilds on the main thread, so an unbounded `stat()` here
        // beachballs the whole app after an external disk drops. Skip the
        // filesystem entirely for a fenced volume, and otherwise bound the wait.
        if VolumeFence.isFenced(path) {
            creationDateCache[path] = .distantPast
            return .distantPast
        }
        let attrs = FileSystemProbe.attributes(path, timeout: 0.5)
        let date = attrs?[.creationDate] as? Date ?? .distantPast
        // Only cache a definitive answer. A timeout leaves the entry out so a
        // remounted volume can still learn its real creation date later.
        if attrs != nil {
            creationDateCache[path] = date
        }
        return date
    }

    /// Selected worktree id, so the fleet can mark the current row (accent border).
    var selectedId: String = ""

    // Focused AppKit contract exposed to unit tests without leaking mutable UI.
    var groupingModeForTesting: WorktreeGroupingMode { groupingMode }
    var groupingMenuTitlesForTesting: [String] { groupingMenu.items.map(\.title) }
    var groupingMenuKeyEquivalentsForTesting: [String] { groupingMenu.items.map(\.keyEquivalent) }
    var checkedGroupingModesForTesting: [WorktreeGroupingMode] {
        groupingMenu.items.compactMap { item in
            guard item.state == .on, let rawValue = item.representedObject as? String else { return nil }
            return WorktreeGroupingMode(rawValue: rawValue)
        }
    }
    var renderedGroupTitlesForTesting: [String] { renderedGroupTitles }
    var fullRenderCountForTesting: Int { fullRenderCount }
    /// Project titles behind the rendered "add worktree" buttons, in group order.
    var addWorktreeProjectsForTesting: [String] {
        headerButtons(matching: Self.addWorktreeButtonIdentifier)
            .compactMap { addWorktreeProjects[safeIndex: $0.tag] }
    }
    /// Project titles whose group headers offer "Close Project…".
    var closeableProjectsForTesting: [String] {
        stack.arrangedSubviews
            .compactMap { ($0 as? GroupHeaderView)?.projectNameForTesting }
    }
    /// Project titles behind the rendered project-more buttons, in group order.
    var closeProjectButtonsForTesting: [String] {
        headerButtons(matching: Self.closeProjectButtonIdentifier)
            .compactMap { projectMenuTargets[safeIndex: $0.tag]?.project }
    }
    func simulateCloseProjectForTesting(_ project: String) {
        onCloseProject?(project)
    }

    private func headerButtons(matching identifier: NSUserInterfaceItemIdentifier) -> [NSButton] {
        stack.arrangedSubviews
            .compactMap { ($0 as? GroupHeaderView)?.contentRowForTesting }
            .flatMap { $0.arrangedSubviews }
            .compactMap { $0 as? NSButton }
            .filter { $0.identifier == identifier }
    }
    /// The leading dot each rendered row is showing, keyed by worktree path.
    var rowGlyphsForTesting: [String: String] {
        rowViewsByID.mapValues(\.dotGlyphForTesting)
    }
    /// The label each rendered row is wearing, keyed by worktree path.
    var rowLabelsForTesting: [String: SessionLabel?] {
        rowViewsByID.mapValues(\.labelForTesting)
    }

    /// Repaint one row's ribbon now, without waiting for the next list rebuild.
    /// The cached panes take the label too: a grouping switch, an unpause or
    /// another row's status edge re-renders from them, and would otherwise
    /// strip the ribbon until the coordinator next rebuilds the rows.
    func setLabel(_ label: SessionLabel?, forWorktree path: String) {
        for index in latestPanes.indices where latestPanes[index].worktreePath == path {
            latestPanes[index].label = label
        }
        rowViewsByID[path]?.applyLabel(label)
    }
    var renderedSelectedRowIDForTesting: String? { rowViewsByID[selectedId] == nil ? nil : selectedId }
    /// Ids of every row currently painting the hover tint — more than one means
    /// the scroll-leaves-a-trail bug is back.
    var hoveredRowIDsForTesting: [String] {
        rowViewsByID.filter { $0.value.isHoveredForTesting }.keys.sorted()
    }
    func simulateRowHoverForTesting(id: String, entered: Bool) {
        guard let row = rowViewsByID[id] else { return }
        rowHoverChanged(row, entered: entered)
    }
    var revealedRowIDForTesting: String? { revealedRowID }
    func rowRuntimeTextForTesting(id: String) -> String? { rowViewsByID[id]?.runtimeTextForTesting }
    func rowPRTextForTesting(id: String) -> String? { rowViewsByID[id]?.prTextForTesting }
    func rowTitleTextForTesting(id: String) -> String? { rowViewsByID[id]?.titleTextForTesting }
    func rowTitleFrameForTesting(id: String) -> NSRect? { rowViewsByID[id]?.titleFrameForTesting }
    var groupingButtonToolTipForTesting: String? { groupingButton.toolTip }
    var groupingButtonAccessibilityLabelForTesting: String? { groupingButton.accessibilityLabel() }
    var groupingButtonRefusesFirstResponderForTesting: Bool { groupingButton.refusesFirstResponder }
    func selectGroupingModeForTesting(_ mode: WorktreeGroupingMode) { applyGroupingMode(mode) }

    private func pin(_ v: NSView) {
        v.translatesAutoresizingMaskIntoConstraints = false
        v.leadingAnchor.constraint(equalTo: stack.leadingAnchor, constant: 15).isActive = true
        v.trailingAnchor.constraint(equalTo: stack.trailingAnchor, constant: -15).isActive = true
    }

    private func makeGroupHeader(group: WorktreeGroup, topGap: CGFloat) -> NSView {
        var views: [NSView] = []
        if let status = group.status {
            let unseen = group.id == .unseen
            let color = unseen ? UnseenCompletion.color : status.color
            if status == .running {
                views.append(SpinnerDotView(color: status.color))
            } else {
                let glyph = NSTextField(labelWithString: unseen ? UnseenCompletion.glyph : status.glyph)
                glyph.font = AppFont.mono(size: 8)
                glyph.textColor = color
                views.append(glyph)
            }

            let title = NSTextField(labelWithString: unseen ? UnseenCompletion.groupTitle : status.groupLabel)
            title.font = AppFont.mono(size: 11)
            title.textColor = color
            title.lineBreakMode = .byTruncatingTail
            views.append(title)

            let count = NSTextField(labelWithString: "\(group.items.count)")
            count.font = AppFont.mono(size: 11)
            count.textColor = Self.inkFaint
            views.append(count)
        } else {
            let title = NSTextField(labelWithString: group.title)
            title.font = AppFont.mono(size: 11, weight: .semibold)
            title.textColor = Self.inkDim
            title.lineBreakMode = .byTruncatingTail
            title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            views.append(title)
        }

        // Project groups (Group by Project / Expand All Panes) carry a trailing
        // "+" that opens the helm prefilled with `/worktree @<project>`, and
        // show a subtle base-branch tag when explicitly overridden (e.g. `dev`).
        var trailingButtons: [NSButton] = []
        let projectName: String?
        let repoPath: String?
        if case .repository = group.id {
            projectName = group.title
            let mainPath = group.items.first(where: \.isMainWorktree)?.path
            let resolvedRepo = mainPath ?? group.items.first.map { ProjectBaseBranchStore.mainRepoPath(for: $0.path) }
            repoPath = resolvedRepo
            if let resolvedRepo, let configured = ProjectBaseBranchStore.shared.configuredBase(forMainRepo: resolvedRepo) {
                let badge = NSTextField(labelWithString: configured)
                badge.font = AppFont.mono(size: 10)
                badge.textColor = Self.inkFaint
                badge.lineBreakMode = .byTruncatingTail
                badge.setContentHuggingPriority(.required, for: .horizontal)
                views.append(badge)
            }
            let spacer = NSView()
            spacer.translatesAutoresizingMaskIntoConstraints = false
            spacer.heightAnchor.constraint(equalToConstant: 1).isActive = true
            spacer.setContentHuggingPriority(.defaultLow - 1, for: .horizontal)
            spacer.setContentCompressionResistancePriority(.init(1), for: .horizontal)
            views.append(spacer)
            trailingButtons.append(makeAddWorktreeButton(project: group.title))
            trailingButtons.append(makeProjectMoreButton(project: group.title, repoPath: resolvedRepo))
            views.append(contentsOf: trailingButtons)
        } else {
            projectName = nil
            repoPath = nil
        }

        let row = NSStackView(views: views)
        row.orientation = .horizontal
        row.spacing = 4
        row.alignment = .centerY
        row.edgeInsets = NSEdgeInsets(top: topGap, left: 0, bottom: 5, right: 0)
        for button in trailingButtons {
            button.translatesAutoresizingMaskIntoConstraints = false
            button.widthAnchor.constraint(equalToConstant: 20).isActive = true
            button.heightAnchor.constraint(equalToConstant: 20).isActive = true
            button.setContentHuggingPriority(.required, for: .horizontal)
            button.setContentCompressionResistancePriority(.required, for: .horizontal)
        }

        let header = GroupHeaderView(contentRow: row, projectName: projectName, repoPath: repoPath)
        header.menuProvider = { [weak self] project, repo in
            self?.buildProjectMenu(project: project, repoPath: repo)
        }
        return header
    }

    /// Builds the project menu shared by the trailing `⋯` button and header
    /// right-click: Default Base Branch picker + Close Project….
    private func buildProjectMenu(project: String, repoPath: String?) -> NSMenu {
        let menu = NSMenu()
        if let repoPath, !repoPath.isEmpty {
            let current = ProjectBaseBranchStore.shared.configuredBase(forRepoOrWorktree: repoPath)
            let detected = ProjectBaseBranchStore.originHeadBranch(in: repoPath)
            let branches = ProjectBaseBranchStore.orderedBranchesForMenu(
                WorktreeCreator.listBranches(repoPath: repoPath)
            )

            let baseMenu = NSMenu()
            let autoTitle = detected.map { "Auto (\($0))" } ?? "Auto (origin/HEAD)"
            let autoItem = NSMenuItem(title: autoTitle, action: #selector(selectProjectBaseBranchMenuItem(_:)), keyEquivalent: "")
            autoItem.target = self
            autoItem.representedObject = ProjectBaseBranchChoice(repoPath: repoPath, branch: nil)
            autoItem.state = current == nil ? .on : .off
            baseMenu.addItem(autoItem)

            if !branches.isEmpty {
                baseMenu.addItem(.separator())
                for branch in branches {
                    let branchItem = NSMenuItem(title: branch, action: #selector(selectProjectBaseBranchMenuItem(_:)), keyEquivalent: "")
                    branchItem.target = self
                    branchItem.representedObject = ProjectBaseBranchChoice(repoPath: repoPath, branch: branch)
                    branchItem.state = current == branch ? .on : .off
                    baseMenu.addItem(branchItem)
                }
            }

            let submenuTitle = current.map { "Default Base Branch (\($0))" } ?? "Default Base Branch"
            let parentItem = NSMenuItem(title: submenuTitle, action: nil, keyEquivalent: "")
            parentItem.submenu = baseMenu
            menu.addItem(parentItem)
            menu.addItem(.separator())
        }
        let closeItem = NSMenuItem(title: "Close Project…", action: #selector(closeProjectMenuItem(_:)), keyEquivalent: "")
        closeItem.target = self
        closeItem.representedObject = project
        menu.addItem(closeItem)
        return menu
    }

    private final class ProjectBaseBranchChoice: NSObject {
        let repoPath: String
        let branch: String?
        init(repoPath: String, branch: String?) {
            self.repoPath = repoPath
            self.branch = branch
        }
    }

    @objc private func selectProjectBaseBranchMenuItem(_ sender: NSMenuItem) {
        guard let choice = sender.representedObject as? ProjectBaseBranchChoice else { return }
        onSetProjectBaseBranch?(choice.repoPath, choice.branch)
    }

    @objc private func closeProjectMenuItem(_ sender: NSMenuItem) {
        guard let project = sender.representedObject as? String else { return }
        onCloseProject?(project)
    }

    /// Project group header — also exposes the project menu on right-click.
    private final class GroupHeaderView: NSView {
        var menuProvider: ((String, String?) -> NSMenu?)?
        private let projectName: String?
        private let repoPath: String?
        private let contentRow: NSStackView

        init(contentRow: NSStackView, projectName: String?, repoPath: String?) {
            self.contentRow = contentRow
            self.projectName = projectName
            self.repoPath = repoPath
            super.init(frame: .zero)
            addSubview(contentRow)
            contentRow.translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                contentRow.leadingAnchor.constraint(equalTo: leadingAnchor),
                contentRow.trailingAnchor.constraint(equalTo: trailingAnchor),
                contentRow.topAnchor.constraint(equalTo: topAnchor),
                contentRow.bottomAnchor.constraint(equalTo: bottomAnchor),
            ])
            if let projectName {
                setAccessibilityIdentifier("dashboard.projectHeader.\(projectName)")
            }
        }
        required init?(coder: NSCoder) { fatalError() }

        var projectNameForTesting: String? { projectName }
        var contentRowForTesting: NSStackView { contentRow }

        override func menu(for event: NSEvent) -> NSMenu? {
            guard let projectName else { return nil }
            return menuProvider?(projectName, repoPath)
        }
    }

    /// Trailing "add worktree" affordance on a project group header. Equivalent
    /// to typing `/worktree @<project>` in the helm.
    private func makeAddWorktreeButton(project: String) -> NSButton {
        let button = HeaderIconButton()
        button.isBordered = false
        button.bezelStyle = .inline
        button.refusesFirstResponder = true
        if let image = NSImage(systemSymbolName: "plus", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 11, weight: .medium)) {
            button.image = image
            button.title = ""
            button.imagePosition = .imageOnly
            button.imageScaling = .scaleNone
        } else {
            button.title = "+"
            button.font = AppFont.mono(size: 12)
        }
        button.contentTintColor = Self.inkFaint
        let description = "Add worktree to \(project)"
        button.toolTip = description
        button.setAccessibilityLabel(description)
        button.identifier = Self.addWorktreeButtonIdentifier
        button.target = self
        button.action = #selector(addWorktreeClicked(_:))
        button.tag = addWorktreeProjects.count
        addWorktreeProjects.append(project)
        return button
    }

    @objc private func addWorktreeClicked(_ sender: NSButton) {
        guard let project = addWorktreeProjects[safeIndex: sender.tag] else { return }
        // Anchor to this long-lived view, not the button: the fleet re-renders on
        // every status poll, and a popover whose anchor view leaves the hierarchy
        // closes itself — which read as "the form collapses while I type".
        onAddWorktree?(project, sender.convert(sender.bounds, to: self), self)
    }

    /// Trailing "more" (`⋯`) affordance on a project group header: opens the
    /// project menu (Default Base Branch + Close Project…).
    private func makeProjectMoreButton(project: String, repoPath: String?) -> NSButton {
        let button = HeaderIconButton()
        button.isBordered = false
        button.bezelStyle = .inline
        button.refusesFirstResponder = true
        if let image = NSImage(systemSymbolName: "ellipsis", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 12, weight: .medium)) {
            button.image = image
            button.title = ""
            button.imagePosition = .imageOnly
            button.imageScaling = .scaleNone
        } else {
            button.title = "⋯"
            button.font = AppFont.mono(size: 12)
        }
        button.contentTintColor = Self.inkFaint
        let description = "More options for \(project)"
        button.toolTip = description
        button.setAccessibilityLabel(description)
        button.identifier = Self.closeProjectButtonIdentifier
        button.target = self
        button.action = #selector(projectMoreClicked(_:))
        button.tag = projectMenuTargets.count
        projectMenuTargets.append((project, repoPath))
        return button
    }

    /// Fixed-size rounded-hover icon button for project group header actions
    /// (`+` and `⋯`) so thin glyphs like `ellipsis` always have a reliable
    /// 20×20pt hit target and clear hover feedback across every project row.
    private final class HeaderIconButton: NSButton {
        private var tracking: NSTrackingArea?
        private var hovered = false { didSet { updateAppearance() } }

        override init(frame frameRect: NSRect) {
            super.init(frame: frameRect)
            wantsLayer = true
            layer?.cornerRadius = 5
        }
        required init?(coder: NSCoder) { fatalError() }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let area = NSTrackingArea(
                rect: bounds,
                options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                owner: self,
                userInfo: nil
            )
            addTrackingArea(area)
            tracking = area
        }

        override func mouseEntered(with event: NSEvent) {
            hovered = true
        }

        override func mouseExited(with event: NSEvent) {
            hovered = false
        }

        private func updateAppearance() {
            layer?.backgroundColor = hovered
                ? NSColor.labelColor.withAlphaComponent(0.08).cgColor
                : NSColor.clear.cgColor
            contentTintColor = hovered ? DashboardOverviewView.ink : DashboardOverviewView.inkFaint
        }
    }

    @objc private func projectMoreClicked(_ sender: NSButton) {
        guard let target = projectMenuTargets[safeIndex: sender.tag] else { return }
        let menu = buildProjectMenu(project: target.project, repoPath: target.repoPath)
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: sender.bounds.maxY + 2), in: sender)
    }

    // MARK: - Fleet row

    /// Two-line navigator item under a repo group:
    /// ```
    /// ●  current pane title                         time
    ///    branch  git info                           N panes
    /// ```
    /// Title and branch share a text column so their leading edges align.
    private final class RowView: NSView, FleetHoverRow {
        var onTap: ((String) -> Void)?
        /// Pointer entered (`true`) or left (`false`) this row. The list, not the
        /// row, decides what that means — see `FleetHoverRow`.
        var onHoverChanged: ((FleetHoverRow, Bool) -> Void)?
        var onDelete: ((String) -> Void)?
        var onReturn: ((String) -> Void)?
        /// Args: this row's worktree path and the chosen colour (nil = None).
        var onSetLabel: ((String, SessionLabel?) -> Void)?
        /// Refreshed by `update` rather than fixed at init: a row is keyed by its
        /// station id, and a worktree transfer (`handleNewBranch`) re-registers the
        /// same stations under a new path. A reused row that kept its original
        /// `path` would open, reveal, and *delete* the worktree it used to be.
        private var path: String
        private var isMainWorktree: Bool
        /// Set on the repo's integration checkout, which cannot be returned.
        private var isIntegration: Bool
        private var selected: Bool
        private let showsRepository: Bool
        /// Ribbon down the row's left edge carrying the worktree's label colour.
        /// A subview, not a sibling: hover resolution walks up from the view under
        /// the pointer to find the row.
        private let ribbon = NSView()
        private var label: SessionLabel?
        private let staticDot: NSTextField
        private let runningDot: SpinnerDotView
        /// Shown while Delete/Return is assessing or tearing the worktree down —
        /// a muted spinner so it is not mistaken for an agent that is running.
        private let busySpinner: SpinnerDotView
        /// Stands in for the dot on a worktree that is ready to clean up — quiet
        /// for a day, nothing left to PR (`WorktreeRowInfo.isCleanupCandidate`).
        private let cleanupIcon: NSImageView
        private let titleLabel: NSTextField
        private let timeLabel: NSTextField
        private let branchLabel: NSTextField
        private let gitLabel: NSTextField
        /// `#12 ✓` — the branch's PR, its CI and its review.
        private let prLabel: NSTextField
        private var prURL: String?
        private let paneCountLabel: NSTextField
        private let repositoryLabel: NSTextField?
        /// Whether the pointer is currently inside, so a selection change can
        /// repaint without losing the hover tint on the row being left behind.
        private var hovered = false
        private var pending = false
        private var lastStatus: AgentStatus = .unknown
        private var isCleanupCandidate = false

        private static let cornerRadius: CGFloat = 8
        /// Thin enough to live in the gutter before the status dot (leading + 10),
        /// inset vertically so the row's rounded corners don't clip it.
        private static let ribbonWidth: CGFloat = 3
        private static let ribbonInset: CGFloat = 6
        private static let cleanupDescription = "Ready to clean up: no activity for 24h and nothing left to PR"
        private static let pendingPulseKey = "seahelm.pendingPulse"
        /// One beat, matched to the fleet list's other selection feedback.
        static let selectionFadeDuration: CFTimeInterval = 0.18
        private static let highlightFill = NSColor(name: nil) { appearance in
            appearance.isDark
                ? NSColor.white.withAlphaComponent(0.10)
                : NSColor.black.withAlphaComponent(0.08)
        }
        private static let hoverFill = NSColor(name: nil) { appearance in
            appearance.isDark
                ? NSColor.white.withAlphaComponent(0.05)
                : NSColor.black.withAlphaComponent(0.04)
        }

        private static func label(_ s: String, _ color: NSColor, _ size: CGFloat,
                                  weight: NSFont.Weight = .regular) -> NSTextField {
            let l = NSTextField(labelWithString: s)
            l.font = AppFont.mono(size: size, weight: weight)
            l.textColor = color
            l.lineBreakMode = .byTruncatingTail
            // Every label in this row is one line by design. Without the cap, a
            // title carrying newlines wraps and the row grows to fit it.
            l.maximumNumberOfLines = 1
            return l
        }
        private static func spacer() -> NSView {
            let v = NSView()
            v.translatesAutoresizingMaskIntoConstraints = false
            v.setContentHuggingPriority(.defaultLow, for: .horizontal)
            v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            return v
        }

        init(pane: WorktreeRowInfo, status: AgentStatus, selected: Bool,
             showsRepository: Bool, isIntegration: Bool = false) {
            self.path = pane.worktreePath
            self.isMainWorktree = pane.isMainWorktree
            self.isIntegration = isIntegration
            self.selected = selected
            self.showsRepository = showsRepository
            self.staticDot = Self.label(status.glyph, status.color, 8)
            // The spinner is only ever visible while the row is `.running`, and it
            // now outlives the status it was built under (rows are reused across
            // incremental updates), so pin it to `.running`'s colour rather than
            // whatever status happened to be current at construction time.
            self.runningDot = SpinnerDotView(color: AgentStatus.running.color)
            self.busySpinner = SpinnerDotView(color: DashboardOverviewView.inkDim)
            self.cleanupIcon = NSImageView()
            self.titleLabel = Self.label(pane.currentPaneTitle, DashboardOverviewView.ink, 12)
            self.timeLabel = Self.label(pane.currentPaneRunTime, DashboardOverviewView.inkFaint, 10)
            let branch = pane.thread.isEmpty ? pane.name : pane.thread
            self.branchLabel = Self.label(branch, DashboardOverviewView.inkDim, 11)
            self.gitLabel = NSTextField(labelWithString: "")
            self.prLabel = NSTextField(labelWithString: "")
            self.paneCountLabel = Self.label(pane.paneCount > 0 ? "\(pane.paneCount) panes" : "—",
                                             DashboardOverviewView.inkFaint, 10)
            if showsRepository {
                let repo = Self.label(pane.project.isEmpty ? "Unknown project" : pane.project,
                                      ProjectColor.color(for: pane.project), 10, weight: .semibold)
                self.repositoryLabel = repo
            } else {
                self.repositoryLabel = nil
            }
            super.init(frame: .zero)
            wantsLayer = true
            layer?.cornerRadius = Self.cornerRadius
            layer?.masksToBounds = true
            setAccessibilityElement(true)
            setAccessibilityIdentifier("chrome.worktreeRow.\(pane.id)")
            setAccessibilityLabel(pane.name)
            applyBackground(hovered: false)
            // Both dots are plain `addSubview` children (not stack-arranged), so
            // the label-backed one has to opt out of autoresizing constraints by
            // hand — `SpinnerDotView` already does it in its own init.
            staticDot.translatesAutoresizingMaskIntoConstraints = false
            staticDot.setContentHuggingPriority(.required, for: .horizontal)
            staticDot.setContentCompressionResistancePriority(.required, for: .horizontal)
            runningDot.setContentHuggingPriority(.required, for: .horizontal)
            runningDot.setContentCompressionResistancePriority(.required, for: .horizontal)
            busySpinner.setContentHuggingPriority(.required, for: .horizontal)
            busySpinner.setContentCompressionResistancePriority(.required, for: .horizontal)
            busySpinner.isHidden = true
            cleanupIcon.image = NSImage(systemSymbolName: DashboardOverviewView.cleanupSymbolName,
                                        accessibilityDescription: Self.cleanupDescription)?
                .withSymbolConfiguration(.init(pointSize: 9, weight: .medium))
            cleanupIcon.contentTintColor = DashboardOverviewView.inkDim
            cleanupIcon.toolTip = Self.cleanupDescription
            cleanupIcon.translatesAutoresizingMaskIntoConstraints = false
            cleanupIcon.isHidden = true
            titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            timeLabel.setContentHuggingPriority(.required, for: .horizontal)

            // Line 1: current pane title                         time
            let line1 = NSStackView()
            line1.orientation = .horizontal
            line1.alignment = .centerY
            line1.spacing = 7
            line1.translatesAutoresizingMaskIntoConstraints = false
            line1.addArrangedSubview(titleLabel)
            line1.addArrangedSubview(Self.spacer())
            line1.addArrangedSubview(timeLabel)

            // Line 2: branch  git info                              N panes
            branchLabel.setContentHuggingPriority(.defaultHigh, for: .horizontal)
            branchLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

            gitLabel.attributedStringValue = Self.gitInfoAttributed(pane.gitStats)
            gitLabel.translatesAutoresizingMaskIntoConstraints = false
            gitLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
            // Above the branch name (which truncates first) and the PR badge:
            // at the branch's own priority the stack squeezed the numbers to
            // nothing on any row whose branch name filled the line.
            gitLabel.setContentCompressionResistancePriority(.defaultLow + 2, for: .horizontal)
            paneCountLabel.setContentHuggingPriority(.required, for: .horizontal)

            let line2 = NSStackView()
            line2.orientation = .horizontal
            line2.alignment = .firstBaseline
            line2.spacing = 8
            line2.translatesAutoresizingMaskIntoConstraints = false
            if let repository = repositoryLabel {
                repository.setContentHuggingPriority(.defaultHigh, for: .horizontal)
                repository.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
                line2.addArrangedSubview(repository)
            }
            line2.addArrangedSubview(branchLabel)
            line2.addArrangedSubview(gitLabel)
            prLabel.translatesAutoresizingMaskIntoConstraints = false
            prLabel.setContentHuggingPriority(.defaultHigh, for: .horizontal)
            prLabel.setContentCompressionResistancePriority(.defaultLow + 1, for: .horizontal)
            prLabel.isHidden = true
            line2.addArrangedSubview(prLabel)
            line2.addArrangedSubview(Self.spacer())
            line2.addArrangedSubview(paneCountLabel)

            let textCol = NSStackView(views: [line1, line2])
            textCol.orientation = .vertical
            textCol.spacing = 3
            textCol.alignment = .leading
            textCol.translatesAutoresizingMaskIntoConstraints = false

            ribbon.wantsLayer = true
            ribbon.translatesAutoresizingMaskIntoConstraints = false
            addSubview(ribbon)
            addSubview(staticDot)
            addSubview(runningDot)
            addSubview(busySpinner)
            addSubview(cleanupIcon)
            addSubview(textCol)
            NSLayoutConstraint.activate([
                ribbon.leadingAnchor.constraint(equalTo: leadingAnchor),
                ribbon.topAnchor.constraint(equalTo: topAnchor, constant: Self.ribbonInset),
                ribbon.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -Self.ribbonInset),
                ribbon.widthAnchor.constraint(equalToConstant: Self.ribbonWidth),

                textCol.leadingAnchor.constraint(equalTo: staticDot.trailingAnchor, constant: 7),
                textCol.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
                textCol.topAnchor.constraint(equalTo: topAnchor, constant: 8),
                textCol.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),

                staticDot.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
                staticDot.centerYAnchor.constraint(equalTo: line1.centerYAnchor),
                runningDot.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
                runningDot.centerYAnchor.constraint(equalTo: line1.centerYAnchor),
                busySpinner.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
                busySpinner.centerYAnchor.constraint(equalTo: line1.centerYAnchor),
                // Centred on the dot rather than sharing its leading edge: the
                // symbol is wider than the glyph, and the text column is pinned
                // to the glyph, so it must not shift when the icon swaps in.
                cleanupIcon.centerXAnchor.constraint(equalTo: staticDot.centerXAnchor),
                cleanupIcon.centerYAnchor.constraint(equalTo: line1.centerYAnchor),

                line1.widthAnchor.constraint(equalTo: textCol.widthAnchor),
                line2.widthAnchor.constraint(equalTo: textCol.widthAnchor),
            ])
            applyContent(pane: pane, status: status)
            applyLabel(pane.label)
        }
        required init?(coder: NSCoder) { fatalError() }

        /// Path the pending set matches against after a rebuild.
        var worktreePathForPending: String { path }

        /// Compact git summary "+adds −dels  ↑ahead↓behind" (lines still to go into a
        /// PR: uncommitted plus committed-not-in-base), colored. Empty when
        /// there are no changes and no divergence (or stats not yet resolved).
        /// Built once: `AppFont.mono` constructs a descriptor and resolves a font
        /// each call, and this ran per row per repaint.
        fileprivate static let gitFont = AppFont.mono(size: 10)

        private var renderedPR: WorktreePRStatus?
        var prTextForTesting: String { prLabel.isHidden ? "" : prLabel.stringValue }

        static func gitInfoAttributed(_ stats: WorktreeGitStats?) -> NSAttributedString {
            guard let stats, !stats.isEmpty else { return NSAttributedString() }
            let font = gitFont
            let result = NSMutableAttributedString()
            func append(_ s: String, _ color: NSColor) {
                result.append(NSAttributedString(string: s, attributes: [.font: font, .foregroundColor: color]))
            }
            if stats.added > 0 { append("+\(stats.added)", DashboardOverviewView.emerald) }
            if stats.removed > 0 {
                if result.length > 0 { append(" ", DashboardOverviewView.inkFaint) }
                append("\u{2212}\(stats.removed)", DashboardOverviewView.red)
            }
            if stats.hasAheadBehind {
                if result.length > 0 { append("  ", DashboardOverviewView.inkFaint) }
                var ab = ""
                if let ahead = stats.ahead, ahead > 0 { ab += "\u{2191}\(ahead)" }
                if let behind = stats.behind, behind > 0 { ab += "\u{2193}\(behind)" }
                append(ab, DashboardOverviewView.inkFaint)
            }
            return result
        }

        func update(pane: WorktreeRowInfo, status: AgentStatus, selected: Bool,
                    isIntegration: Bool = false) {
            path = pane.worktreePath
            isMainWorktree = pane.isMainWorktree
            self.isIntegration = isIntegration
            setSelected(selected, animated: false)
            setAccessibilityLabel(pane.name)
            applyContent(pane: pane, status: status)
            // Refreshed here rather than through `structureSignature`: a label
            // change is content, so it takes the incremental path.
            applyLabel(pane.label)
        }

        var dotGlyphForTesting: String {
            if !cleanupIcon.isHidden { return DashboardOverviewView.cleanupSymbolName }
            return staticDot.isHidden ? "◐" : staticDot.stringValue
        }
        var runtimeTextForTesting: String { timeLabel.stringValue }
        var titleTextForTesting: String { titleLabel.stringValue }
        var titleFrameForTesting: NSRect { titleLabel.frame }

        /// The git summary this row last rendered, so an unchanged one is not
        /// re-attributed. `hasRenderedGit` distinguishes "no stats yet" from
        /// "stats resolved to nothing", which `nil` alone cannot.
        private var renderedGitStats: WorktreeGitStats?
        private var hasRenderedGit = false

        /// `NSTextField.stringValue` invalidates layout and schedules display
        /// whether or not the value differs, and the sampled main thread spent
        /// its time in exactly that machinery (`_NSCGSTransaction`,
        /// `CATransaction`). Most repaints rewrite a row with what it already
        /// says, so compare first.
        private static func setText(_ field: NSTextField, _ value: String) {
            guard field.stringValue != value else { return }
            field.stringValue = value
        }

        private func applyContent(pane: WorktreeRowInfo, status: AgentStatus) {
            if let nextTitle = pane.rowTitle {
                Self.setText(titleLabel, nextTitle)
            } else if titleLabel.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Self.setText(titleLabel, PaneTitleResolver.shortenPath(pane.worktreePath))
            }

            // Unlike the title, a duration must be allowed to disappear: it falls
            // back to the activity age once the pane stops, and that is "" when
            // unknown. Holding the last value there would leave a dead pane
            // reading "12s" next to an idle dot. Only a *running* row keeps its
            // last known figure, so a live counter never blanks mid-flight.
            let nextRuntime = pane.currentPaneRunTime.trimmingCharacters(in: .whitespacesAndNewlines)
            if !nextRuntime.isEmpty || status != .running {
                Self.setText(timeLabel, nextRuntime)
            }

            let nextBranch = pane.rowSubtitle
            if !nextBranch.isEmpty {
                Self.setText(branchLabel, nextBranch)
            }
            if !hasRenderedGit || renderedGitStats != pane.gitStats {
                hasRenderedGit = true
                renderedGitStats = pane.gitStats
                gitLabel.attributedStringValue = Self.gitInfoAttributed(pane.gitStats)
            }
            if renderedPR != pane.prStatus {
                renderedPR = pane.prStatus
                prURL = pane.prStatus?.url
                prLabel.attributedStringValue = DashboardOverviewView.prAttributed(pane.prStatus)
                prLabel.toolTip = pane.prStatus?.summary
                prLabel.setAccessibilityLabel(pane.prStatus?.summary)
                prLabel.isHidden = pane.prStatus == nil
            }
            Self.setText(paneCountLabel, pane.paneCount > 0 ? "\(pane.paneCount) panes" : "—")
            if let repositoryLabel, showsRepository {
                let project = pane.project.isEmpty ? "Unknown project" : pane.project
                Self.setText(repositoryLabel, project)
                let color = ProjectColor.color(for: project)
                if repositoryLabel.textColor != color { repositoryLabel.textColor = color }
            }
            // The dot says what the agent is doing — or, at rest, that it
            // finished something nobody has read yet.
            let unseen = status == .idle && pane.hasUnseenCompletion
            let glyph = unseen ? UnseenCompletion.glyph : status.glyph
            let color = unseen ? UnseenCompletion.color : status.color
            let dotTip = unseen ? UnseenCompletion.toolTip : nil
            if staticDot.toolTip != dotTip { staticDot.toolTip = dotTip }
            Self.setText(staticDot, glyph)
            if staticDot.textColor != color { staticDot.textColor = color }
            lastStatus = status
            isCleanupCandidate = pane.isCleanupCandidate
            applyDotVisibility()
        }

        /// Status vs busy vs ready to clean up: only one of the four leading
        /// marks is visible.
        private func applyDotVisibility() {
            if pending {
                if !staticDot.isHidden { staticDot.isHidden = true }
                if !runningDot.isHidden { runningDot.isHidden = true }
                if !cleanupIcon.isHidden { cleanupIcon.isHidden = true }
                if busySpinner.isHidden { busySpinner.isHidden = false }
            } else {
                if !busySpinner.isHidden { busySpinner.isHidden = true }
                let running = lastStatus == .running
                // The policy already rules out the checkout and a running
                // pane; checked again so a stale flag can never hide either.
                let cleanup = !running && isCleanupCandidate
                if staticDot.isHidden != (running || cleanup) { staticDot.isHidden = running || cleanup }
                if runningDot.isHidden != !running { runningDot.isHidden = !running }
                if cleanupIcon.isHidden != !cleanup { cleanupIcon.isHidden = !cleanup }
            }
        }

        /// Assessment / delete in flight: muted spinner, dimmed labels, soft pulse.
        func setPending(_ isPending: Bool) {
            guard pending != isPending else { return }
            pending = isPending
            applyDotVisibility()
            let alpha: CGFloat = isPending ? 0.55 : 1
            for view in [titleLabel, timeLabel, branchLabel, gitLabel, prLabel, paneCountLabel, ribbon] as [NSView] {
                view.alphaValue = alpha
            }
            repositoryLabel?.alphaValue = alpha
            if isPending {
                startPendingPulse()
            } else {
                stopPendingPulse()
                applyBackground(hovered: hovered)
            }
        }

        override func mouseDown(with event: NSEvent) { onTap?(path) }

        // MARK: - Context menu

        override func menu(for event: NSEvent) -> NSMenu? {
            let menu = NSMenu()
            for (title, action) in [
                ("Open in Editor", #selector(openInEditorAction)),
                ("Reveal in Finder", #selector(revealInFinderAction)),
                ("Copy Path", #selector(copyPathAction)),
            ] {
                let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
                item.target = self
                menu.addItem(item)
            }
            if prURL != nil, let number = renderedPR?.number {
                let item = NSMenuItem(title: "Open Pull Request #\(number)",
                                      action: #selector(openPullRequestAction), keyEquivalent: "")
                item.target = self
                menu.addItem(item)
            }
            menu.addItem(.separator())
            menu.addItem(labelMenuItem())
            menu.addItem(.separator())
            // Two ways out. Return is the command: ship what the worktree has,
            // then delete. Delete throws it away.
            let returnItem = NSMenuItem(title: "Return…", action: #selector(returnAction), keyEquivalent: "")
            returnItem.target = self
            returnItem.toolTip = "Same as /return: delete outright when everything is merged;"
                + " otherwise commit, push, open a PR, then delete. Asks first."
            if isMainWorktree || isIntegration { returnItem.isEnabled = false }
            menu.addItem(returnItem)
            // One Delete, and it takes the branch with it. Whether to ask is
            // decided from what would be lost, not by a second menu item —
            // see `TerminalCoordinator.confirmAndDeleteWorktree`.
            let deleteItem = NSMenuItem(title: "Delete", action: #selector(deleteAction), keyEquivalent: "")
            deleteItem.target = self
            deleteItem.toolTip = "Remove the worktree and its branch."
                + " Asks first if uncommitted changes or unmerged commits would be lost."
            deleteItem.isEnabled = !pending && !isMainWorktree
            menu.addItem(deleteItem)
            if isMainWorktree {
                deleteItem.isEnabled = false
                deleteItem.toolTip = "Main worktree cannot be deleted."
            }
            if pending {
                returnItem.isEnabled = false
            }
            return menu
        }

        @objc private func openInEditorAction() {
            if !WorktreeShellActions.openInEditor(path) {
                let alert = NSAlert()
                alert.messageText = "No supported editor found"
                alert.informativeText = "Install VS Code, Cursor, Zed, or Xcode to use Open in Editor."
                alert.runModal()
            }
        }

        @objc private func revealInFinderAction() { WorktreeShellActions.revealInFinder(path) }

        @objc private func copyPathAction() { WorktreeShellActions.copyPath(path) }

        @objc private func openPullRequestAction() {
            guard let prURL, let url = URL(string: prURL) else { return }
            NSWorkspace.shared.open(url)
        }

        @objc private func deleteAction() {
            guard !pending else { return }
            onDelete?(path)
        }

        @objc private func returnAction() {
            guard !pending else { return }
            onReturn?(path)
        }

        private var tracking: NSTrackingArea?
        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let t = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
            addTrackingArea(t); tracking = t
        }
        override func mouseEntered(with event: NSEvent) { onHoverChanged?(self, true) }
        override func mouseExited(with event: NSEvent) { onHoverChanged?(self, false) }

        func setHovered(_ hovered: Bool) {
            guard self.hovered != hovered else { return }
            applyBackground(hovered: hovered)
        }

        /// Move the selection highlight on or off this row.
        ///
        /// `⌃⇥` cycles worktrees one row at a time, and repainting instantly made the
        /// highlight teleport — with the fleet list re-rendered underneath it, the
        /// jump read as the list blinking rather than as a move. Cross-fading the
        /// two rows' fills over one short beat is what makes it read as the
        /// highlight travelling to the next / previous worktree.
        func setSelected(_ isSelected: Bool, animated: Bool) {
            guard selected != isSelected else { return }
            selected = isSelected
            guard animated else { applyBackground(hovered: hovered); return }
            let fade = CABasicAnimation(keyPath: "backgroundColor")
            fade.fromValue = layer?.backgroundColor
            fade.duration = Self.selectionFadeDuration
            fade.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            applyBackground(hovered: hovered)
            layer?.add(fade, forKey: "selectionFade")
        }

        private func applyBackground(hovered: Bool) {
            self.hovered = hovered
            // Pending pulse owns the fill while assessment/delete runs.
            guard !pending else { return }
            if selected {
                layer?.backgroundColor = resolvedCGColor(Self.highlightFill)
            } else if hovered {
                layer?.backgroundColor = resolvedCGColor(Self.hoverFill)
            } else {
                layer?.backgroundColor = NSColor.clear.cgColor
            }
        }

        private func startPendingPulse() {
            layer?.removeAnimation(forKey: "selectionFade")
            guard layer?.animation(forKey: Self.pendingPulseKey) == nil else { return }
            let soft = resolvedCGColor(Self.hoverFill)
            let strong = resolvedCGColor(Self.highlightFill)
            layer?.backgroundColor = soft
            guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { return }
            let pulse = CABasicAnimation(keyPath: "backgroundColor")
            pulse.fromValue = soft
            pulse.toValue = strong
            pulse.duration = 0.75
            pulse.autoreverses = true
            pulse.repeatCount = .infinity
            pulse.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            layer?.add(pulse, forKey: Self.pendingPulseKey)
        }

        private func stopPendingPulse() {
            layer?.removeAnimation(forKey: Self.pendingPulseKey)
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            if pending {
                stopPendingPulse()
                startPendingPulse()
            } else {
                applyBackground(hovered: hovered)
            }
            // A layer's CGColor does not follow a dynamic NSColor.
            applyLabel(label)
        }

        /// Paint the ribbon, or hide it when the row is unlabelled.
        func applyLabel(_ newLabel: SessionLabel?) {
            label = newLabel
            ribbon.isHidden = newLabel == nil
            guard let newLabel else { return }
            ribbon.layer?.cornerRadius = Self.ribbonWidth / 2
            ribbon.layer?.backgroundColor = resolvedCGColor(newLabel.color)
        }

        /// Label ▸ None plus the eight swatches, with the current one ticked.
        private func labelMenuItem() -> NSMenuItem {
            let item = NSMenuItem(title: "Label", action: nil, keyEquivalent: "")
            let submenu = NSMenu()
            let none = NSMenuItem(title: "None", action: #selector(clearLabelAction), keyEquivalent: "")
            none.target = self
            none.state = label == nil ? .on : .off
            submenu.addItem(none)
            submenu.addItem(.separator())
            for option in SessionLabel.allCases {
                let swatch = NSMenuItem(title: option.title, action: #selector(setLabelAction(_:)),
                                        keyEquivalent: "")
                swatch.target = self
                swatch.representedObject = option.rawValue
                swatch.image = Self.swatchImage(option)
                swatch.state = option == label ? .on : .off
                submenu.addItem(swatch)
            }
            item.submenu = submenu
            return item
        }

        private static func swatchImage(_ label: SessionLabel) -> NSImage {
            NSImage(size: NSSize(width: 12, height: 12), flipped: false) { rect in
                label.color.setFill()
                NSBezierPath(roundedRect: rect.insetBy(dx: 1, dy: 1), xRadius: 2.5, yRadius: 2.5).fill()
                return true
            }
        }

        @objc private func setLabelAction(_ sender: NSMenuItem) {
            guard let raw = sender.representedObject as? String,
                  let picked = SessionLabel(rawValue: raw) else { return }
            applyLabel(picked)
            onSetLabel?(path, picked)
        }

        @objc private func clearLabelAction() {
            applyLabel(nil)
            onSetLabel?(path, nil)
        }

        var labelForTesting: SessionLabel? { label }
        var isHoveredForTesting: Bool { hovered }
    }

    // MARK: - Pane row (Group by Pane)

    /// Third-level row under a worktree in the expanded "Group by Pane" mode:
    /// an indented, clickable pane. `● pane title`, dimmed unless focused.
    private final class PaneRowView: NSView, FleetHoverRow {
        var onTap: ((String, String) -> Void)?
        /// See `RowView.onHoverChanged`.
        var onHoverChanged: ((FleetHoverRow, Bool) -> Void)?
        private let stationId: String
        /// Carried on the view, not captured in `onTap`: rows outlive a single
        /// render now, and a transferred worktree keeps its station ids.
        private var worktreePath: String
        private let dotLabel: NSTextField
        /// The pane's `#n` — the same number `/status` prints and `/go #n` takes.
        private let handleLabel: NSTextField
        private let titleLabel: NSTextField
        private var hovered = false

        private static let cornerRadius: CGFloat = 6
        private static let hoverFill = NSColor(name: nil) { appearance in
            appearance.isDark
                ? NSColor.white.withAlphaComponent(0.05)
                : NSColor.black.withAlphaComponent(0.04)
        }

        init(pane: PaneDisplayInfo, worktreePath: String) {
            self.stationId = pane.stationId
            self.worktreePath = worktreePath
            self.dotLabel = NSTextField(labelWithString: "\u{25CF}")
            self.handleLabel = NSTextField(labelWithString: pane.handle.map { "#\($0)" } ?? "")
            self.titleLabel = NSTextField(labelWithString: pane.title)
            super.init(frame: .zero)
            wantsLayer = true
            layer?.cornerRadius = Self.cornerRadius
            layer?.masksToBounds = true
            setAccessibilityElement(true)
            setAccessibilityIdentifier("chrome.paneRow.\(pane.stationId)")
            setAccessibilityLabel(pane.title)

            dotLabel.font = AppFont.mono(size: 7)
            dotLabel.translatesAutoresizingMaskIntoConstraints = false
            dotLabel.setContentHuggingPriority(.required, for: .horizontal)
            dotLabel.setContentCompressionResistancePriority(.required, for: .horizontal)

            handleLabel.font = AppFont.mono(size: 11)
            handleLabel.textColor = DashboardOverviewView.inkFaint
            handleLabel.translatesAutoresizingMaskIntoConstraints = false
            handleLabel.setContentHuggingPriority(.required, for: .horizontal)
            handleLabel.setContentCompressionResistancePriority(.required, for: .horizontal)

            titleLabel.font = AppFont.mono(size: 11)
            titleLabel.lineBreakMode = .byTruncatingTail
            titleLabel.translatesAutoresizingMaskIntoConstraints = false
            titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

            addSubview(dotLabel)
            addSubview(handleLabel)
            addSubview(titleLabel)
            NSLayoutConstraint.activate([
                // Indent under the worktree row's status dot + text column.
                dotLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 27),
                dotLabel.centerYAnchor.constraint(equalTo: titleLabel.centerYAnchor),
                handleLabel.leadingAnchor.constraint(equalTo: dotLabel.trailingAnchor, constant: 7),
                handleLabel.centerYAnchor.constraint(equalTo: titleLabel.centerYAnchor),
                titleLabel.leadingAnchor.constraint(equalTo: handleLabel.trailingAnchor, constant: 6),
                titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
                titleLabel.topAnchor.constraint(equalTo: topAnchor, constant: 4),
                titleLabel.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
            ])
            update(pane: pane, worktreePath: worktreePath)
        }
        required init?(coder: NSCoder) { fatalError() }

        override func mouseDown(with event: NSEvent) { onTap?(worktreePath, stationId) }

        func update(pane: PaneDisplayInfo, worktreePath: String) {
            self.worktreePath = worktreePath
            setAccessibilityLabel(pane.title)
            let unseen = pane.status == .idle && pane.unseenCompletion
            dotLabel.textColor = unseen ? UnseenCompletion.color : pane.status.color
            handleLabel.stringValue = pane.handle.map { "#\($0)" } ?? ""
            titleLabel.stringValue = pane.title
            titleLabel.textColor = pane.isFocused ? DashboardOverviewView.inkDim : DashboardOverviewView.inkFaint
        }

        private var tracking: NSTrackingArea?
        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let t = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
            addTrackingArea(t); tracking = t
        }
        override func mouseEntered(with event: NSEvent) { onHoverChanged?(self, true) }
        override func mouseExited(with event: NSEvent) { onHoverChanged?(self, false) }

        func setHovered(_ hovered: Bool) {
            guard self.hovered != hovered else { return }
            self.hovered = hovered
            layer?.backgroundColor = hovered ? resolvedCGColor(Self.hoverFill) : NSColor.clear.cgColor
        }

        var isHoveredForTesting: Bool { hovered }
    }

}

extension DashboardOverviewView {
    /// What the fleet shows while it has no projects: an icon-over-label tile,
    /// centred in the list's space (not a row at the top of it).
    fileprivate final class AddProjectRowView: NSView, FleetHoverRow {
        var onTap: (() -> Void)?
        var onHoverChanged: ((FleetHoverRow, Bool) -> Void)?
        private var hovered = false
        private let badge = NSView()
        private let icon = NSImageView()
        private let title = NSTextField(labelWithString: "Add project")

        private static let hoverFill = NSColor(name: nil) { appearance in
            appearance.isDark
                ? NSColor.white.withAlphaComponent(0.05)
                : NSColor.black.withAlphaComponent(0.04)
        }
        private static let badgeFill = SemanticColors.accentAlpha15
        private static let badgeFillHover = NSColor(name: nil) { a in
            (a.isDark ? NSColor(hex: 0x1fc8da) : NSColor(hex: 0x0e9bb5)).withAlphaComponent(0.26)
        }

        init() {
            super.init(frame: .zero)
            wantsLayer = true
            layer?.cornerRadius = 12
            layer?.masksToBounds = true
            setAccessibilityElement(true)
            setAccessibilityRole(.button)
            setAccessibilityLabel("Add project")
            setAccessibilityIdentifier("dashboard.addProjectRow")
            toolTip = "Add a project folder"

            badge.wantsLayer = true
            badge.layer?.cornerRadius = 22
            badge.translatesAutoresizingMaskIntoConstraints = false

            icon.image = NSImage(systemSymbolName: "folder.badge.plus", accessibilityDescription: nil)?
                .withSymbolConfiguration(.init(pointSize: 19, weight: .regular))
            icon.contentTintColor = SemanticColors.accent
            icon.translatesAutoresizingMaskIntoConstraints = false

            title.font = AppFont.mono(size: 12.5)
            title.textColor = DashboardOverviewView.ink
            title.alignment = .center
            title.translatesAutoresizingMaskIntoConstraints = false

            let hint = NSTextField(labelWithString: "Open a git repository")
            hint.font = AppFont.mono(size: 10.5)
            hint.textColor = DashboardOverviewView.inkFaint
            hint.alignment = .center
            hint.translatesAutoresizingMaskIntoConstraints = false

            addSubview(badge)
            badge.addSubview(icon)
            addSubview(title)
            addSubview(hint)
            NSLayoutConstraint.activate([
                badge.topAnchor.constraint(equalTo: topAnchor, constant: 16),
                badge.centerXAnchor.constraint(equalTo: centerXAnchor),
                badge.widthAnchor.constraint(equalToConstant: 44),
                badge.heightAnchor.constraint(equalToConstant: 44),
                icon.centerXAnchor.constraint(equalTo: badge.centerXAnchor, constant: 1),
                icon.centerYAnchor.constraint(equalTo: badge.centerYAnchor),

                title.topAnchor.constraint(equalTo: badge.bottomAnchor, constant: 12),
                title.centerXAnchor.constraint(equalTo: centerXAnchor),
                hint.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 4),
                hint.centerXAnchor.constraint(equalTo: centerXAnchor),
                hint.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -16),

                widthAnchor.constraint(greaterThanOrEqualTo: title.widthAnchor, constant: 48),
                widthAnchor.constraint(greaterThanOrEqualTo: hint.widthAnchor, constant: 48),
            ])
            applyHoverStyle()
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            applyHoverStyle()
        }

        private func applyHoverStyle() {
            layer?.backgroundColor = hovered ? resolvedCGColor(Self.hoverFill) : NSColor.clear.cgColor
            badge.layer?.backgroundColor = resolvedCGColor(hovered ? Self.badgeFillHover : Self.badgeFill)
        }
        required init?(coder: NSCoder) { fatalError() }

        override func mouseDown(with event: NSEvent) { onTap?() }
        override func accessibilityPerformPress() -> Bool { onTap?(); return true }

        private var tracking: NSTrackingArea?
        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let t = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
            addTrackingArea(t); tracking = t
        }
        override func mouseEntered(with event: NSEvent) { onHoverChanged?(self, true) }
        override func mouseExited(with event: NSEvent) { onHoverChanged?(self, false) }

        func setHovered(_ hovered: Bool) {
            guard self.hovered != hovered else { return }
            self.hovered = hovered
            applyHoverStyle()
        }
    }
}

extension UnseenCompletion {
    /// Filled, in the "unread" blue: an idle dot is hollow and grey, and this is
    /// an idle pane with news — the Mail-style mark reads that at a glance.
    static let glyph = "●"
    static var color: NSColor { SemanticColors.waiting }
    static let toolTip = "Finished — not looked at yet"
}

