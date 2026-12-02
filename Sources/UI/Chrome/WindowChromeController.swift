import AppKit

/// Window chrome shell: sidebar (Fleet) + divider + terminal + divider +
/// Browser, and the Browser toggle over the window's top-right corner.
final class WindowChromeController: NSViewController {
    var onStateChange: ((ChromeLayoutState) -> Void)?

    weak var headerDelegate: ChromeHeaderDelegate? {
        didSet {
            sidebarHeader.delegate = headerDelegate
            terminalHeader.delegate = headerDelegate
        }
    }

    /// Mints the seahelm-web links for the focused pane. The header copies them.
    weak var paneSharing: PaneSharing? {
        didSet { terminalHeader.paneSharing = paneSharing }
    }

    private var state = ChromeLayoutState(
        width: ChromeLayoutMetrics.defaultSidebarWidth,
        collapsed: false,
        activePane: .firstMate
    )

    /// Vibrancy glass for the sidebar only — terminal column is solid Ghostty bg
    /// so the title strip immerses into the surface.
    private let sidebarColumn = NSVisualEffectView()
    private let sidebarHeader = SidebarHeaderView()
    private let sidebarContentHost = NSView()

    /// Overlay hit-target; does not take layout space between the columns.
    private let divider = ChromeDividerView()

    private let terminalColumn = NSView()
    private let terminalHeader = TerminalHeaderView()
    private let terminalContentHost = NSView()

    /// Third column: files, diffs, pages. Shown or hidden window-wide
    /// (`ChromeLayoutState.browserVisible`); in compact it is not laid out and a
    /// drawer over the terminal from the right stands in for it.
    private let browserColumn = NSView()
    private let browserHeader = BrowserHeaderView()
    private let browserContentHost = NSView()
    private let browserDivider = ChromeDividerView()
    private let browserToggle = ChromeIconButton()
    /// Left of the toggle while the column is laid out: fill the window.
    private let browserMaximizeButton = ChromeIconButton()
    private var browserWidthConstraint: NSLayoutConstraint!
    /// The column fills the window in Terminal's place. Not persisted; ends
    /// when the Browser is hidden or the window goes compact.
    private(set) var browserMaximized = false
    /// The maximize button (or ⇧⌘↩ with the keyboard in the Browser).
    var onToggleBrowserMaximized: (() -> Void)?
    /// Holds Terminal at the width it had while the Browser fills the window:
    /// hidden, its grids keep their size, so nothing reflows (or SIGWINCHes)
    /// on the way in or out.
    private var terminalFrozenWidth: NSLayoutConstraint!
    /// Terminal ends where Browser begins (a hidden Browser is 0 wide)…
    private var terminalTrailingToBrowser: NSLayoutConstraint!
    /// …except while the compact drawer floats over it.
    private var terminalTrailingFullBleed: NSLayoutConstraint!
    /// Compact: the Browser drawer is open. Not persisted, and closed on
    /// leaving compact — `browserVisible` is what a wide window goes back to.
    private(set) var browserDrawerOpen = false
    /// The toggle (or ⌘⇧B, routed by MainWindow) was pressed.
    var onToggleBrowser: (() -> Void)?
    /// Browser came on screen or went off it (column or drawer) — the
    /// Terminal column switches between tabs and its split layout on this.
    var onBrowserShownChange: ((Bool) -> Void)?
    private var lastReportedBrowserShown: Bool?
    /// The Browser started or stopped filling the window.
    var onBrowserMaximizedChange: ((Bool) -> Void)?
    private var lastReportedBrowserMaximized = false

    private var sidebarWidthConstraint: NSLayoutConstraint!
    /// Push layout: terminal leads off the sidebar's trailing edge.
    private var terminalLeadingPinned: NSLayoutConstraint!
    /// Overlay (compact peek): terminal stays full-bleed; sidebar floats above.
    private var terminalLeadingFullBleed: NSLayoutConstraint!
    /// Dim hit-target over the terminal while the compact drawer is open.
    private let drawerDim = DrawerDimView()
    /// Bumped per collapse animation so a superseded one's completion is a no-op.
    private var collapseGeneration = 0
    private var colorSchemeObserver: NSObjectProtocol?

    /// Compact mode: expanding the left column floats over the terminal instead
    /// of pushing it. Set by MainWindow whenever `compactActive` flips.
    private(set) var floatsSidebarOverTerminal = false

    /// Fired when the user dismisses the compact drawer by clicking the dim.
    var onDismissFloatingSidebar: (() -> Void)?

    /// Last pane/repo title from the live terminal. Restored when an overlay closes.
    private var lastPaneTitle = ""
    /// When set, the chrome title shows the file/changelog overlay name instead
    /// of the pane title (single title strip — no second header in the overlay).
    private var overlayTitle: String?

    // MARK: - Lifecycle

    override func loadView() {
        let root = ChromeRootView()
        root.wantsLayer = true
        root.onAppearanceChange = { [weak self] in
            self?.refreshChromeAppearance()
        }
        view = root
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        setupHierarchy()
        setupConstraints()
        divider.onDragBegan = { [weak self] in
            self?.handleDividerDragBegan()
        }
        divider.onDrag = { [weak self] deltaX in
            self?.handleDividerDrag(deltaX: deltaX)
        }
        divider.onDragEnded = { [weak self] in
            self?.handleDividerDragEnded()
        }
        browserDivider.onDragBegan = {
            GhosttyBridge.shared.beginLiveResize(pinHeight: true)
        }
        browserDivider.onDrag = { [weak self] deltaX in
            self?.handleBrowserDividerDrag(deltaX: deltaX)
        }
        browserDivider.onDragEnded = { [weak self] in
            guard let self else { return }
            self.view.layoutSubtreeIfNeeded()
            GhosttyBridge.shared.endLiveResize()
            // Unlike the sidebar drag, this one reflows the terminals once it
            // ends: Browser moves by hundreds of points, and a grid left at the
            // old width shows half a column of nothing (or cuts lines off).
            GhosttyBridge.shared.resyncAfterWindowResize()
            self.onStateChange?(self.state)
        }
        colorSchemeObserver = NotificationCenter.default.addObserver(
            forName: .ghosttyColorSchemeDidChange,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.refreshTerminalImmersion()
        }
        applyState(state, animated: false)
    }

    deinit {
        if let colorSchemeObserver {
            NotificationCenter.default.removeObserver(colorSchemeObserver)
        }
    }

    // MARK: - Public API

    func setSidebarContent(_ view: NSView) {
        replaceContent(in: sidebarContentHost, with: view)
    }

    func setTerminalContent(_ view: NSView) {
        replaceContent(in: terminalContentHost, with: view)
    }

    func setBrowserContent(_ view: NSView) {
        replaceContent(in: browserContentHost, with: view)
    }

    /// The Browser header: its tab strip shows the selected worktree's tabs.
    var browserTabsHeader: BrowserHeaderView { browserHeader }

    func applyState(_ newState: ChromeLayoutState, animated: Bool) {
        state = newState
        syncHeaders(animated: animated)
        if animated {
            // Set before the slide so the Browser's width rides its layout
            // pass. A forced layout or grid resync here would snap the slide,
            // and settling the dim would cut its fade; the slide's settle
            // resyncs the grids once it lands.
            layoutBrowser(resync: false, settlesDim: false)
            layoutColumns(animated: true)
        } else {
            layoutColumns(animated: false)
            layoutBrowser(resync: true)
        }
    }

    /// Compact only: open or close the Browser drawer over the terminal.
    func setBrowserDrawerOpen(_ open: Bool) {
        let open = open && floatsSidebarOverTerminal
        guard browserDrawerOpen != open else { return }
        browserDrawerOpen = open
        layoutBrowser(resync: false)
    }

    /// Whether Browser is on screen right now, as a column or as the drawer.
    var isBrowserShown: Bool {
        floatsSidebarOverTerminal ? browserDrawerOpen : state.browserVisible
    }

    func updateTerminalTitle(repo: String, pane: String) {
        // Immersive chrome: show the current pane title only — unless a file /
        // changelog overlay is borrowing the title strip.
        lastPaneTitle = pane.isEmpty ? repo : pane
        if overlayTitle == nil {
            terminalHeader.setPaneTitle(lastPaneTitle)
        }
    }

    /// Offer to fork the focused pane into `worktreeName`; nil hides the offer.
    func updateForkTarget(_ worktreeName: String?) {
        terminalHeader.setForkTarget(worktreeName)
    }

    /// Mark the focused pane as forked into another pane; nil clears it.
    func updateForkedInto(title: String?, toolTip: String?) {
        terminalHeader.setForkedInto(title: title, toolTip: toolTip)
    }

    var onOpenFork: (() -> Void)? {
        get { terminalHeader.onOpenFork }
        set { terminalHeader.onOpenFork = newValue }
    }

    var onForkPane: (() -> Void)? {
        get { terminalHeader.onForkPane }
        set { terminalHeader.onForkPane = newValue }
    }

    /// Resident memory of the focused pane's session tree, or nil to clear.
    func updateTerminalMemory(_ bytes: UInt64?) {
        terminalHeader.setPaneMemory(bytes)
    }

    /// First Mate is over the terminal side: the header becomes its (see
    /// `TerminalHeaderView.setFirstMateMode`).
    func setFirstMateMode(_ on: Bool) {
        terminalHeader.setFirstMateMode(on)
    }

    func updateFirstMateMemory(_ bytes: UInt64?) {
        terminalHeader.setFirstMateMemory(bytes)
    }

    /// Drive the chrome title from a center overlay (file / changelog). Pass
    /// `nil` to restore the live pane title.
    func setOverlayTitle(_ title: String?) {
        overlayTitle = title?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let overlayTitle, !overlayTitle.isEmpty {
            terminalHeader.setPaneTitle(overlayTitle)
        } else {
            overlayTitle = nil
            terminalHeader.setPaneTitle(lastPaneTitle)
        }
    }

    func trafficLightHostView(collapsed: Bool) -> NSView {
        collapsed ? terminalHeader.trafficLightSlot : sidebarHeader.trafficLightSlot
    }

    func setWorktreeContextEnabled(_ enabled: Bool) {
        sidebarHeader.setWorktreeContextEnabled(enabled)
        terminalHeader.setWorktreeContextEnabled(enabled)
    }

    /// Compact's pane tab strip lives on the header row, so presenting panes
    /// as tabs costs no extra row. The header owns the strip; the dashboard
    /// populates it through `paneStrip`.
    var paneStrip: EditTabStripView { terminalHeader.paneStrip }

    func setHoistedStrips(_ mode: HeaderStripMode) {
        terminalHeader.setHoistedStrips(mode)
    }

    /// Compact: sidebar peeks as a left drawer over the terminal (no push).
    /// Does not restart a collapse animation — MainWindow flips this around the
    /// enter/exit collapse so the terminal leading mode updates without a snap.
    func setFloatsSidebarOverTerminal(_ floats: Bool) {
        guard floatsSidebarOverTerminal != floats else { return }
        floatsSidebarOverTerminal = floats
        if !floats { browserDrawerOpen = false }
        applyTerminalLeadingMode()
        settleDrawerDim(visible: floats && !state.isCollapsed)
        refreshSidebarShadow()
        layoutBrowser(resync: true)
        if !state.isCollapsed {
            view.layoutSubtreeIfNeeded()
        }
    }

    /// View that owns `Region.titlebar` keyboard focus for the current collapse state.
    func titlebarRegionFocusTarget() -> NSView {
        state.isCollapsed ? terminalHeader : sidebarHeader
    }

    /// Apply / clear the visual + first-responder focus for `Region.titlebar`.
    /// Targets the live chrome header icon strip — never a title-bar accessory.
    func setTitlebarRegionFocused(_ focused: Bool) {
        let target = titlebarRegionFocusTarget()
        let other = state.isCollapsed ? sidebarHeader as NSView : terminalHeader as NSView
        applyRegionHighlight(to: other, focused: false)
        applyRegionHighlight(to: target, focused: focused)
        if focused, let window = view.window {
            // Prefer the first icon button so keyboard activation lands on chrome tools.
            let icon = firstIconButton(in: target) ?? target
            window.makeFirstResponder(icon)
        }
    }

    // MARK: - Setup

    private func setupHierarchy() {
        configureColumnGlass(sidebarColumn)
        sidebarColumn.translatesAutoresizingMaskIntoConstraints = false
        sidebarColumn.setAccessibilityIdentifier("chrome.sidebarColumn")

        sidebarContentHost.translatesAutoresizingMaskIntoConstraints = false
        sidebarContentHost.wantsLayer = true
        sidebarContentHost.layer?.backgroundColor = NSColor.clear.cgColor
        sidebarContentHost.setAccessibilityIdentifier("chrome.sidebarContent")

        terminalColumn.wantsLayer = true
        terminalColumn.translatesAutoresizingMaskIntoConstraints = false
        terminalColumn.setAccessibilityIdentifier("chrome.terminalColumn")

        terminalContentHost.translatesAutoresizingMaskIntoConstraints = false
        terminalContentHost.wantsLayer = true
        terminalContentHost.layer?.backgroundColor = NSColor.clear.cgColor
        terminalContentHost.setAccessibilityIdentifier("chrome.terminalContent")

        browserColumn.wantsLayer = true
        browserColumn.translatesAutoresizingMaskIntoConstraints = false
        browserColumn.setAccessibilityIdentifier("chrome.browserColumn")
        browserColumn.isHidden = true
        browserColumn.shadow = NSShadow()
        browserColumn.layer?.masksToBounds = false

        browserContentHost.translatesAutoresizingMaskIntoConstraints = false
        browserContentHost.wantsLayer = true
        browserContentHost.setAccessibilityIdentifier("chrome.browserContent")

        browserDivider.setAccessibilityIdentifier("chrome.browserDivider")
        browserDivider.setAccessibilityLabel("Resize browser")
        browserDivider.isHidden = true

        configureBrowserToggle()

        refreshTerminalImmersion()

        sidebarHeader.delegate = headerDelegate
        terminalHeader.delegate = headerDelegate

        // Terminal first so a floating sidebar + dim can sit above it.
        view.addSubview(terminalColumn)
        view.addSubview(drawerDim)
        view.addSubview(browserColumn)
        view.addSubview(sidebarColumn)
        view.addSubview(divider)
        view.addSubview(browserDivider)
        view.addSubview(browserToggle)
        view.addSubview(browserMaximizeButton)

        browserColumn.addSubview(browserHeader)
        browserColumn.addSubview(browserContentHost)

        sidebarColumn.addSubview(sidebarHeader)
        sidebarColumn.addSubview(sidebarContentHost)

        terminalColumn.addSubview(terminalHeader)
        terminalColumn.addSubview(terminalContentHost)

        drawerDim.translatesAutoresizingMaskIntoConstraints = false
        drawerDim.isHidden = true
        drawerDim.alphaValue = 0
        drawerDim.onClick = { [weak self] in
            guard let self else { return }
            self.setBrowserDrawerOpen(false)
            if !self.state.isCollapsed { self.onDismissFloatingSidebar?() }
        }
        drawerDim.setAccessibilityIdentifier("chrome.drawerDim")

        // Soft edge when the sidebar floats over the terminal.
        sidebarColumn.wantsLayer = true
        sidebarColumn.shadow = NSShadow()
        sidebarColumn.layer?.masksToBounds = false
    }

    private func setupConstraints() {
        sidebarWidthConstraint = sidebarColumn.widthAnchor.constraint(
            equalToConstant: ChromeLayoutMetrics.defaultSidebarWidth)
        terminalLeadingPinned = terminalColumn.leadingAnchor.constraint(
            equalTo: sidebarColumn.trailingAnchor)
        terminalLeadingFullBleed = terminalColumn.leadingAnchor.constraint(
            equalTo: view.leadingAnchor)
        terminalLeadingFullBleed.isActive = false
        browserWidthConstraint = browserColumn.widthAnchor.constraint(equalToConstant: 0)
        terminalTrailingToBrowser = terminalColumn.trailingAnchor.constraint(
            equalTo: browserColumn.leadingAnchor)
        terminalTrailingFullBleed = terminalColumn.trailingAnchor.constraint(
            equalTo: view.trailingAnchor)
        terminalTrailingFullBleed.isActive = false
        terminalFrozenWidth = terminalColumn.widthAnchor.constraint(equalToConstant: 0)

        NSLayoutConstraint.activate([
            sidebarColumn.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            sidebarColumn.topAnchor.constraint(equalTo: view.topAnchor),
            sidebarColumn.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            sidebarWidthConstraint,

            sidebarHeader.leadingAnchor.constraint(equalTo: sidebarColumn.leadingAnchor),
            sidebarHeader.trailingAnchor.constraint(equalTo: sidebarColumn.trailingAnchor),
            sidebarHeader.topAnchor.constraint(equalTo: sidebarColumn.topAnchor),

            sidebarContentHost.leadingAnchor.constraint(equalTo: sidebarColumn.leadingAnchor),
            sidebarContentHost.trailingAnchor.constraint(equalTo: sidebarColumn.trailingAnchor),
            sidebarContentHost.topAnchor.constraint(equalTo: sidebarHeader.bottomAnchor),
            sidebarContentHost.bottomAnchor.constraint(equalTo: sidebarColumn.bottomAnchor),

            // Push mode by default — overlay mode swaps the leading constraint.
            terminalLeadingPinned,
            terminalTrailingToBrowser,
            terminalColumn.topAnchor.constraint(equalTo: view.topAnchor),
            terminalColumn.bottomAnchor.constraint(equalTo: view.bottomAnchor),

            terminalHeader.leadingAnchor.constraint(equalTo: terminalColumn.leadingAnchor),
            terminalHeader.trailingAnchor.constraint(equalTo: terminalColumn.trailingAnchor),
            terminalHeader.topAnchor.constraint(equalTo: terminalColumn.topAnchor),

            terminalContentHost.leadingAnchor.constraint(equalTo: terminalColumn.leadingAnchor),
            terminalContentHost.trailingAnchor.constraint(equalTo: terminalColumn.trailingAnchor),
            terminalContentHost.topAnchor.constraint(equalTo: terminalHeader.bottomAnchor),
            terminalContentHost.bottomAnchor.constraint(equalTo: terminalColumn.bottomAnchor),

            drawerDim.leadingAnchor.constraint(equalTo: terminalColumn.leadingAnchor),
            drawerDim.trailingAnchor.constraint(equalTo: terminalColumn.trailingAnchor),
            drawerDim.topAnchor.constraint(equalTo: terminalColumn.topAnchor),
            drawerDim.bottomAnchor.constraint(equalTo: terminalColumn.bottomAnchor),

            // 1px line centered on the seam; wider hit target overlays both sides.
            divider.centerXAnchor.constraint(equalTo: sidebarColumn.trailingAnchor),
            divider.topAnchor.constraint(equalTo: view.topAnchor),
            divider.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            divider.widthAnchor.constraint(equalToConstant: ChromeLayoutMetrics.dividerHitWidth),

            browserColumn.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            browserColumn.topAnchor.constraint(equalTo: view.topAnchor),
            browserColumn.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            browserWidthConstraint,

            browserHeader.leadingAnchor.constraint(equalTo: browserColumn.leadingAnchor),
            browserHeader.trailingAnchor.constraint(equalTo: browserColumn.trailingAnchor),
            browserHeader.topAnchor.constraint(equalTo: browserColumn.topAnchor),

            browserContentHost.leadingAnchor.constraint(equalTo: browserColumn.leadingAnchor),
            browserContentHost.trailingAnchor.constraint(equalTo: browserColumn.trailingAnchor),
            browserContentHost.topAnchor.constraint(equalTo: browserHeader.bottomAnchor),
            browserContentHost.bottomAnchor.constraint(equalTo: browserColumn.bottomAnchor),

            browserDivider.centerXAnchor.constraint(equalTo: browserColumn.leadingAnchor),
            browserDivider.topAnchor.constraint(equalTo: view.topAnchor),
            browserDivider.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            browserDivider.widthAnchor.constraint(equalToConstant: ChromeLayoutMetrics.dividerHitWidth),

            browserToggle.trailingAnchor.constraint(
                equalTo: view.trailingAnchor, constant: -ChromeLayoutMetrics.browserToggleInset),
            browserToggle.centerYAnchor.constraint(
                equalTo: view.topAnchor, constant: ChromeLayoutMetrics.headerHeight / 2),
            browserMaximizeButton.trailingAnchor.constraint(
                equalTo: browserToggle.leadingAnchor, constant: -2),
            browserMaximizeButton.centerYAnchor.constraint(equalTo: browserToggle.centerYAnchor),
        ])
    }

    // MARK: - Browser column

    private func configureBrowserToggle() {
        let config = NSImage.SymbolConfiguration(pointSize: 12, weight: .medium)
        if let image = NSImage(systemSymbolName: "sidebar.right",
                               accessibilityDescription: "Toggle Browser") {
            browserToggle.image = image.withSymbolConfiguration(config)
        }
        browserToggle.bezelStyle = .recessed
        browserToggle.isBordered = false
        browserToggle.imagePosition = .imageOnly
        browserToggle.target = self
        browserToggle.action = #selector(browserToggleClicked)
        browserToggle.translatesAutoresizingMaskIntoConstraints = false
        browserToggle.setAccessibilityIdentifier("chrome.icon.browser")
        browserToggle.setAccessibilityLabel("Toggle Browser")
        browserToggle.toolTip = "Show or hide the Browser (⇧⌘B)"
        browserToggle.wantsLayer = true
        browserToggle.layer?.cornerRadius = 7
        NSLayoutConstraint.activate([
            browserToggle.widthAnchor.constraint(equalToConstant: ChromeLayoutMetrics.browserToggleSize),
            browserToggle.heightAnchor.constraint(equalToConstant: ChromeLayoutMetrics.browserToggleSize),
        ])
        refreshBrowserToggleTint()

        browserMaximizeButton.bezelStyle = .recessed
        browserMaximizeButton.isBordered = false
        browserMaximizeButton.imagePosition = .imageOnly
        browserMaximizeButton.target = self
        browserMaximizeButton.action = #selector(browserMaximizeClicked)
        browserMaximizeButton.translatesAutoresizingMaskIntoConstraints = false
        browserMaximizeButton.setAccessibilityIdentifier("chrome.icon.browserMaximize")
        browserMaximizeButton.wantsLayer = true
        browserMaximizeButton.layer?.cornerRadius = 7
        browserMaximizeButton.isHidden = true
        NSLayoutConstraint.activate([
            browserMaximizeButton.widthAnchor.constraint(equalToConstant: ChromeLayoutMetrics.browserToggleSize),
            browserMaximizeButton.heightAnchor.constraint(equalToConstant: ChromeLayoutMetrics.browserToggleSize),
        ])
        refreshBrowserMaximizeButton()
    }

    @objc private func browserToggleClicked() {
        onToggleBrowser?()
    }

    @objc private func browserMaximizeClicked() {
        onToggleBrowserMaximized?()
    }

    private func refreshBrowserMaximizeButton() {
        let symbol = browserMaximized
            ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right"
        let label = browserMaximized ? "Restore Terminal" : "Fill the Window with the Browser"
        let config = NSImage.SymbolConfiguration(pointSize: 11, weight: .medium)
        browserMaximizeButton.image = NSImage(systemSymbolName: symbol, accessibilityDescription: label)?
            .withSymbolConfiguration(config)
        browserMaximizeButton.setAccessibilityLabel(label)
        browserMaximizeButton.setAccessibilityValue(browserMaximized ? "filled" : "column")
        browserMaximizeButton.toolTip = browserMaximized
            ? "Bring the Terminal back (⇧⌘↩)" : "Fill the window with the Browser (⇧⌘↩)"
        browserMaximizeButton.contentTintColor = browserMaximized
            ? SemanticColors.accent
            : GhosttyBridge.shared.terminalChromeForeground.withAlphaComponent(0.55)
    }

    /// Fill the window with the docked Browser column, or give Terminal its
    /// room back. Only while the column is laid out (shown, not compact).
    func setBrowserMaximized(_ maximized: Bool) {
        let maximized = maximized && state.browserVisible && !floatsSidebarOverTerminal
        guard browserMaximized != maximized else { return }
        browserMaximized = maximized
        layoutBrowser(resync: true)
    }

    private func refreshBrowserToggleTint() {
        browserToggle.contentTintColor = isBrowserShown
            ? SemanticColors.accent
            : GhosttyBridge.shared.terminalChromeForeground.withAlphaComponent(0.55)
        browserToggle.setAccessibilityValue(isBrowserShown ? "shown" : "hidden")
    }

    /// Fleet's laid-out width, for the room left to Terminal and Browser.
    private var fleetWidthForBrowser: CGFloat {
        guard !state.isCollapsed, !floatsSidebarOverTerminal else { return 0 }
        return ChromeLayoutMetrics.clampWidth(state.width, windowWidth: windowWidthForClamp())
    }

    /// The Browser column's width for the current state and window: the
    /// column's when shown in a wide window, the drawer's in compact, else 0.
    private func browserTargetWidth() -> CGFloat {
        let windowWidth = windowWidthForClamp()
        if floatsSidebarOverTerminal {
            guard browserDrawerOpen else { return 0 }
            return BrowserFit.drawerWidth(preferred: state.browserWidth, windowWidth: windowWidth)
        }
        guard state.browserVisible else { return 0 }
        if browserMaximized {
            return max(windowWidth - fleetWidthForBrowser, ChromeLayoutMetrics.minBrowserWidth)
        }
        return BrowserFit.columnWidth(preferred: state.browserWidth, windowWidth: windowWidth,
                                      fleetWidth: fleetWidthForBrowser)
    }

    /// Lay the Browser column (or drawer) out for the current state. `resync`
    /// re-sizes the terminal grids when Terminal's width moved; a window
    /// resize does that on its own and passes false.
    private func layoutBrowser(resync: Bool, settlesDim: Bool = true) {
        // Filling the window only holds while the column is laid out.
        if browserMaximized && (!state.browserVisible || floatsSidebarOverTerminal) {
            browserMaximized = false
        }
        let drawer = floatsSidebarOverTerminal && browserDrawerOpen
        if browserMaximized && !terminalFrozenWidth.isActive {
            terminalFrozenWidth.constant = max(terminalColumn.frame.width, ChromeLayoutMetrics.minTerminalWidth)
        }
        let width = browserTargetWidth()
        let widthChanged = abs(browserWidthConstraint.constant - width) > 0.5
        if browserMaximized {
            terminalTrailingToBrowser.isActive = false
            terminalTrailingFullBleed.isActive = false
            terminalFrozenWidth.isActive = true
        } else if drawer {
            terminalFrozenWidth.isActive = false
            terminalTrailingToBrowser.isActive = false
            terminalTrailingFullBleed.isActive = true
        } else {
            terminalFrozenWidth.isActive = false
            terminalTrailingFullBleed.isActive = false
            terminalTrailingToBrowser.isActive = true
        }
        terminalColumn.isHidden = browserMaximized
        let docked = width > 0 && !drawer
        browserMaximizeButton.isHidden = !docked
        // With no fleet beside it, the filling column keeps clear of the
        // traffic lights, as the terminal header does.
        browserHeader.setLeadingInset(browserMaximized && fleetWidthForBrowser == 0
            ? ChromeLayoutMetrics.trafficLightClearance : 0)
        refreshBrowserMaximizeButton()
        browserWidthConstraint.constant = width
        browserColumn.isHidden = width == 0
        browserDivider.isHidden = width == 0 || drawer || browserMaximized
        if drawer {
            browserColumn.shadow?.shadowColor = NSColor.black.withAlphaComponent(0.35)
            browserColumn.shadow?.shadowBlurRadius = 18
            browserColumn.shadow?.shadowOffset = NSSize(width: -4, height: 0)
        } else {
            browserColumn.shadow?.shadowColor = nil
            browserColumn.shadow?.shadowBlurRadius = 0
            browserColumn.shadow?.shadowOffset = .zero
        }
        // The toggle sits over whichever header is rightmost.
        let reserve = ChromeLayoutMetrics.browserToggleSize + ChromeLayoutMetrics.browserToggleInset
        terminalHeader.setTrailingReserve(width > 0 && !drawer ? 0 : reserve)
        if settlesDim {
            settleDrawerDim(visible: floatsSidebarOverTerminal && !state.isCollapsed)
        }
        refreshBrowserToggleTint()
        if lastReportedBrowserShown != isBrowserShown {
            lastReportedBrowserShown = isBrowserShown
            onBrowserShownChange?(isBrowserShown)
        }
        if lastReportedBrowserMaximized != browserMaximized {
            lastReportedBrowserMaximized = browserMaximized
            onBrowserMaximizedChange?(browserMaximized)
        }
        // Terminal's width is held while the Browser fills the window.
        guard resync, widthChanged, !drawer, !browserMaximized else { return }
        view.layoutSubtreeIfNeeded()
        GhosttyBridge.shared.resyncAfterWindowResize()
    }

    private func handleBrowserDividerDrag(deltaX: CGFloat) {
        guard state.browserVisible, !floatsSidebarOverTerminal else { return }
        let next = BrowserFit.draggedWidth(browserWidthConstraint.constant - deltaX,
                                           windowWidth: windowWidthForClamp(),
                                           fleetWidth: fleetWidthForBrowser)
        guard abs(next - browserWidthConstraint.constant) > 0.1 else { return }
        state.browserWidth = next
        browserWidthConstraint.constant = next
    }

    /// A window resize re-fits the column: Terminal gives way to its minimum,
    /// then Browser to its own.
    override func viewDidLayout() {
        super.viewDidLayout()
        guard !browserColumn.isHidden else { return }
        let width = browserTargetWidth()
        if abs(browserWidthConstraint.constant - width) > 0.5 {
            browserWidthConstraint.constant = width
        }
    }

    private func applyTerminalLeadingMode() {
        let overlay = floatsSidebarOverTerminal
        terminalLeadingPinned.isActive = !overlay
        terminalLeadingFullBleed.isActive = overlay
        // Divider drag is meaningless while floating (terminal is not beside it).
        divider.isHidden = overlay || state.isCollapsed
        refreshSidebarShadow()
    }

    private func refreshSidebarShadow() {
        let floating = floatsSidebarOverTerminal && !state.isCollapsed
        if floating {
            sidebarColumn.shadow?.shadowColor = NSColor.black.withAlphaComponent(0.35)
            sidebarColumn.shadow?.shadowBlurRadius = 18
            sidebarColumn.shadow?.shadowOffset = NSSize(width: 4, height: 0)
        } else {
            sidebarColumn.shadow?.shadowColor = nil
            sidebarColumn.shadow?.shadowBlurRadius = 0
            sidebarColumn.shadow?.shadowOffset = .zero
        }
    }

    // MARK: - Layout

    private func syncHeaders(animated: Bool) {
        sidebarHeader.setActivePane(state.activePane)
        terminalHeader.setActivePane(state.activePane)
        terminalHeader.setCollapsed(state.isCollapsed, animated: animated)
    }

    private func layoutColumns(animated: Bool) {
        // Fast repeat ⌘B — or a non-animated apply landing mid-slide — leaves an
        // earlier animation in flight; letting its completion run would settle
        // the sidebar to the state it was chasing, not the one we're now in.
        collapseGeneration &+= 1
        let generation = collapseGeneration

        let collapsed = state.isCollapsed
        let floating = floatsSidebarOverTerminal
        let targetSidebarWidth = collapsed
            ? 0
            : ChromeLayoutMetrics.clampWidth(state.width, windowWidth: windowWidthForClamp())

        applyTerminalLeadingMode()

        // Icons live in the collapsed terminal header, so the sidebar header is
        // hidden while collapsed — but only once the slide is over, or it
        // vanishes at frame 0 and the hand-off looks like a pop rather than a move.
        if !collapsed {
            sidebarColumn.isHidden = false
            divider.isHidden = floating
            sidebarHeader.isHidden = false
            if floating {
                prepareDrawerDim(visible: true)
            }
        }

        let reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        let duration: TimeInterval = (!animated || reduceMotion)
            ? 0
            : ChromeLayoutMetrics.collapseAnimationDuration

        // Overlay peeks do not change the terminal column width — skip the
        // live-resize pin that would otherwise suppress the next real sync.
        let pinsTerminal = !floating

        if duration == 0 {
            let widthChanged = abs(sidebarWidthConstraint.constant - targetSidebarWidth) > 0.5
            sidebarWidthConstraint.constant = targetSidebarWidth
            sidebarColumn.alphaValue = 1
            divider.alphaValue = 1
            settle(collapsed: collapsed)
            view.layoutSubtreeIfNeeded()
            if pinsTerminal && widthChanged {
                GhosttyBridge.shared.resyncAfterWindowResize()
            }
            return
        }

        // Cross-fade alongside the width. Sliding alone kept the contents fully
        // opaque right up to the clipping edge, so the panel read as guillotined
        // rather than dismissed.
        sidebarColumn.alphaValue = collapsed ? 1 : 0
        divider.alphaValue = (collapsed || floating) ? 1 : 0
        if floating {
            drawerDim.alphaValue = collapsed ? 1 : 0
            drawerDim.isHidden = false
        }

        // Defer PTY set_size for the whole slide — otherwise every animation
        // frame reflows the terminal grid (SIGWINCH storm) while the sidebar moves.
        // Set the constant plainly, then animate the layout pass that consumes
        // it. Mixing the two AppKit idioms — `.animator().constant` AND an
        // in-group `layoutSubtreeIfNeeded()` — is what made this look instant:
        // the forced layout resolved the constraint immediately, so the group
        // had nothing left to interpolate and its completion fired on the next
        // frame. (Collapse snapped outright; expand only appeared to move.)
        sidebarWidthConstraint.constant = targetSidebarWidth

        if pinsTerminal {
            GhosttyBridge.shared.beginLiveResize(pinHeight: true)
        }
        NSAnimationContext.runAnimationGroup({ context in
            context.duration = duration
            context.timingFunction = ChromeLayoutMetrics.collapseTimingFunction
            context.allowsImplicitAnimation = true
            self.sidebarColumn.animator().alphaValue = collapsed ? 0 : 1
            if !floating {
                self.divider.animator().alphaValue = collapsed ? 0 : 1
            }
            if floating {
                self.drawerDim.animator().alphaValue = collapsed ? 0 : 1
            }
            self.view.layoutSubtreeIfNeeded()
        }, completionHandler: nil)

        // Deliberately NOT the group's completionHandler. That fires as soon as
        // the group's own NSAnimations are done, which is roughly the next frame
        // — the width is carried by Core Animation and outlives it. Settling
        // there set `isHidden = true` mid-slide, which cancels the in-flight
        // animation and snaps the sidebar shut. Collapse looked instant; expand
        // survived only because its settle happens to be a no-op.
        DispatchQueue.main.asyncAfter(deadline: .now() + duration) { [weak self] in
            if pinsTerminal {
                // Unconditional: every beginLiveResize needs its end, including the
                // one belonging to a slide that a newer ⌘B has already superseded.
                GhosttyBridge.shared.endLiveResize()
            }
            guard let self, self.collapseGeneration == generation else { return }
            self.settle(collapsed: collapsed)
            // pinHeight endLiveResize suppresses grid sync — the terminal just
            // gained/lost the sidebar's width, so force a real resync now.
            if pinsTerminal {
                GhosttyBridge.shared.resyncAfterWindowResize()
            }
        }
    }

    /// Park the sidebar in its resting state. Alpha is transition-only, so it
    /// always returns to 1 — `isHidden` is what actually keeps a collapsed
    /// sidebar out of layout and hit-testing.
    private func settle(collapsed: Bool) {
        sidebarColumn.isHidden = collapsed
        divider.isHidden = collapsed || floatsSidebarOverTerminal
        sidebarHeader.isHidden = collapsed
        sidebarColumn.alphaValue = 1
        divider.alphaValue = 1
        refreshSidebarShadow()
        settleDrawerDim(visible: floatsSidebarOverTerminal && !collapsed)
    }

    private func prepareDrawerDim(visible: Bool) {
        guard visible else { return }
        drawerDim.isHidden = false
        view.addSubview(drawerDim, positioned: .below, relativeTo: sidebarColumn)
    }

    private func settleDrawerDim(visible: Bool) {
        let browserDrawer = floatsSidebarOverTerminal && browserDrawerOpen
        if visible || browserDrawer {
            drawerDim.isHidden = false
            drawerDim.alphaValue = 1
            // Below every open drawer: the Browser drawer sits under the fleet's.
            view.addSubview(drawerDim, positioned: .below,
                            relativeTo: browserDrawer ? browserColumn : sidebarColumn)
        } else {
            drawerDim.alphaValue = 0
            drawerDim.isHidden = true
        }
    }

    private func handleDividerDragBegan() {
        // Pin height: sidebar drag is horizontal-only; avoid row jitter → SIGWINCH.
        GhosttyBridge.shared.beginLiveResize(pinHeight: true)
    }

    private func handleDividerDrag(deltaX: CGFloat) {
        guard !state.isCollapsed, !floatsSidebarOverTerminal else { return }
        let next = ChromeLayoutMetrics.clampWidth(
            state.width + deltaX,
            windowWidth: windowWidthForClamp()
        )
        guard next != state.width else { return }
        state.width = next
        sidebarWidthConstraint.constant = next
        // Let AppKit layout on the next pass — forcing layout every delta was
        // amplifying sub-pixel height jitter into extra PTY resizes.
    }

    private func handleDividerDragEnded() {
        view.layoutSubtreeIfNeeded()
        // endLiveResize(pinHeight) skips PTY set_size — see GhosttyNSView.
        GhosttyBridge.shared.endLiveResize()
        onStateChange?(state)
    }

    private func windowWidthForClamp() -> CGFloat {
        let width = view.bounds.width
        return width > 0 ? width : (view.window?.frame.width ?? 1200)
    }

    private func replaceContent(in host: NSView, with content: NSView) {
        host.subviews.forEach { $0.removeFromSuperview() }
        content.translatesAutoresizingMaskIntoConstraints = false
        host.addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: host.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: host.trailingAnchor),
            content.topAnchor.constraint(equalTo: host.topAnchor),
            content.bottomAnchor.constraint(equalTo: host.bottomAnchor),
        ])
    }

    /// Column vibrancy — same materials as `WindowStyling.glassBackgroundConfig`.
    private func configureColumnGlass(_ effect: NSVisualEffectView) {
        effect.blendingMode = .behindWindow
        effect.state = .followsWindowActiveState
        // Theme-independent (see WindowStyling.glassBackgroundConfig): dark's
        // `.hudWindow` let the wallpaper tint the sidebar, and picking by
        // `effectiveAppearance` here raced the toggle's appearance flip anyway.
        effect.material = .underWindowBackground
    }

    private func refreshChromeAppearance() {
        configureColumnGlass(sidebarColumn)
        refreshTerminalImmersion()
    }

    /// Solid Catppuccin bg on the terminal column + immersive title (no glass strip).
    private func refreshTerminalImmersion() {
        let bg = GhosttyBridge.shared.terminalChromeBackground
        terminalColumn.layer?.backgroundColor = bg.cgColor
        browserColumn.layer?.backgroundColor = bg.cgColor
        terminalHeader.refreshImmersion()
        browserHeader.refreshImmersion()
        refreshBrowserToggleTint()
    }

    private func applyRegionHighlight(to view: NSView, focused: Bool) {
        view.wantsLayer = true
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.12
            context.allowsImplicitAnimation = true
            if focused {
                view.layer?.borderWidth = 1.5
                view.layer?.borderColor = Theme.accent.cgColor
                view.layer?.cornerRadius = 6
            } else {
                view.layer?.borderWidth = 0
                view.layer?.borderColor = nil
            }
        }
    }

    private func firstIconButton(in root: NSView) -> NSView? {
        if root is ChromeIconButton { return root }
        for sub in root.subviews {
            if let found = firstIconButton(in: sub) { return found }
        }
        return nil
    }
}

/// Forwards appearance flips so layer fills / vibrancy materials stay in sync.
private final class ChromeRootView: NSView {
    var onAppearanceChange: (() -> Void)?

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        onAppearanceChange?()
    }
}

/// Click-catcher over the terminal while the compact fleet/files drawer is open.
private final class DrawerDimView: NSView {
    var onClick: (() -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.withAlphaComponent(0.28).cgColor
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        layer?.backgroundColor = NSColor.black.withAlphaComponent(0.28).cgColor
    }

    override func mouseDown(with event: NSEvent) {
        onClick?()
    }

    override var mouseDownCanMoveWindow: Bool { false }
}
