import AppKit
import ApplicationServices

enum WindowStyling {
    struct GlassBackgroundConfig {
        let enabled: Bool
        let material: NSVisualEffectView.Material
        let blendingMode: NSVisualEffectView.BlendingMode
    }

    static func glassBackgroundConfig(isDark: Bool) -> GlassBackgroundConfig {
        // One material for both themes. Dark used `.hudWindow`, which is so
        // translucent the wallpaper tinted the whole chrome; the preferred dark
        // look is `.underWindowBackground` (deeper, near-opaque) — previously
        // only reachable by accident via a light→dark toggle race.
        GlassBackgroundConfig(enabled: true, material: .underWindowBackground, blendingMode: .behindWindow)
    }

    static func shouldUseWindowFrameAutosave(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> Bool {
        if environment["XCTestConfigurationFilePath"] != nil {
            return false
        }
        if arguments.contains("-SeahelmUITesting") {
            return false
        }
        if let idx = arguments.firstIndex(of: "-ApplePersistenceIgnoreState"),
           arguments.indices.contains(idx + 1),
           arguments[idx + 1].caseInsensitiveCompare("YES") == .orderedSame {
            return false
        }
        return true
    }

    static func shouldHandleEscShortcut() -> Bool {
        false
    }

    static func trafficLightButtonOriginY(containerHeight: CGFloat, buttonHeight: CGFloat) -> CGFloat {
        (containerHeight / 2) + 1 - (buttonHeight / 2)
    }
}

class MainWindowController: NSWindowController {
    private static let primaryCapsuleDisplayDuration: TimeInterval = 8.0

    private let backgroundEffectView = NSVisualEffectView()
    private let contentContainer = NSView()
    /// Outer Tab-cycle focus among panes / sidebar / chrome header / helm.
    let regionFocus = RegionFocusController()
    private var windowTrackingArea: NSTrackingArea?
    /// The system titlebar view the traffic lights originally live in. They are
    /// reparented into the sidebar header while windowed; fullscreen hands them
    /// back here so macOS drives the native hide/reveal + exit-fullscreen zoom.
    private weak var nativeTrafficLightHome: NSView?
    private var isWindowFullscreen = false
    /// The pending terminal resync after a non-drag window resize.
    private var surfaceSyncAfterResize: DispatchWorkItem?
    private lazy var panelCoordinator: PanelCoordinator = {
        let pc = PanelCoordinator()
        pc.delegate = self
        return pc
    }()

    private var windowChrome: WindowChromeController?
    private var chromeState = ChromeLayoutState(
        width: ChromeLayoutMetrics.defaultSidebarWidth,
        collapsed: false,
        activePane: .firstMate
    )
    /// User's preferred sidebar collapse (`config.sidebar_collapsed`). Compact may
    /// force the chrome collapsed without writing this.
    private var userSidebarCollapsed = false
    /// Narrow-window compact presentation (not persisted).
    private var compactActive = false
    private var compactEvaluateWorkItem: DispatchWorkItem?

    private var dashboardVC: DashboardViewController?
    /// First Mate's view while it is the center overlay; nil otherwise.
    /// First Mate's history while its popover is open; nil otherwise.
    /// The approvals popover's content while it is open; nil otherwise.
    /// Re-reads First Mate's memory for the header while it is shown.
    private var config = Config.load()
    private var settingsViewController: SettingsViewController?
    /// Fleet row lit while a context-menu `/return` is assessing. Cleared when
    /// a sheet appears, the command fails, or the tear-down finishes.
    private var pendingReturnPath: String?
    private var runtimeBackend: String = "seahelmd"
    private var primaryCapsuleNotification: NotificationEntry?
    private var dismissedPrimaryCapsuleNotificationIDs: Set<UUID> = []
    private var primaryCapsuleDismissWorkItem: DispatchWorkItem?
    private lazy var usageSummaryStore = UsageSummaryStore()

    // Vibe-island notch overlay
    private let islandController = IslandPanelController()
    private var configuredIslandLanguage = IslandLanguage.english
    private var islandMateTimer: Timer?
    private var islandMateFetching = false
    private var islandRefreshTimer: Timer?
    private var islandSeenSuggestions = SuggestionSeenSet()
    /// Suggestion orders already surfaced through the First Mate sidebar. Tracked
    /// separately from `islandSeenSuggestions`: the island's set is also advanced by
    /// its 10s fallback timer, which would eat the "new order" edge this needs.
    private var revealedSuggestions = SuggestionSeenSet()

    // Terminal management
    /// GitHub token 解析，来源优先级：
    /// 1. 环境变量 GITHUB_TOKEN / GH_TOKEN
    /// 2. gh CLI (无需 project context)
    /// 3. 系统钥匙串 (无需 project context)
    /// 4. 项目根目录的 .env / .env.local（需要选中 worktree）
    /// 5. 项目根目录的 git config --local github.token（需要选中 worktree）
    private var resolvedGitHubToken: String {
        let repoPath = tabCoordinator.config.selectedWorktreePath
        if let cached = cachedGitHubToken, cached.repoPath == repoPath,
           Date().timeIntervalSince(cached.at) < 300 {
            return cached.token
        }
        let token = Self.resolveGitHubToken(repoPath: repoPath)
        // Only a found token is kept: one missing now may be a `gh auth
        // login` away, and should be looked for again on the next PR tab.
        cachedGitHubToken = token.isEmpty ? nil : (token, repoPath, Date())
        return token
    }

    /// The last token found and where (two sources are per repository): PR
    /// tabs are built often (a list row, a reopen), and finding it may run
    /// `gh auth token` on the main thread.
    private var cachedGitHubToken: (token: String, repoPath: String?, at: Date)?

    /// Static so a background queue can call it with the path read on main;
    /// two of the sources are subprocesses with a deadline.
    static func resolveGitHubToken(repoPath selectedRepoPath: String?) -> String {
        // 1. 环境变量
        if let env = ProcessInfo.processInfo.environment["GITHUB_TOKEN"] ??
            ProcessInfo.processInfo.environment["GH_TOKEN"], !env.isEmpty {
            return env
        }

        // 2. gh CLI — 不需要 project context，只要 gh 装好登录了就能拿到
        if let ghToken = Self.ghAuthToken() {
            return ghToken
        }

        // 3. 系统钥匙串 — 也不需要 project context
        if let helperToken = Self.gitCredentialToken() {
            return helperToken
        }

        // 4-5. 需要 project 目录的来源，有 worktree path 才尝试
        guard let repoPath = selectedRepoPath else { return "" }

        for envFile in [".env", ".env.local"] {
            let url = URL(fileURLWithPath: repoPath).appendingPathComponent(envFile)
            if let token = Self.readEnvFileToken(at: url.path) {
                return token
            }
        }

        if let localToken = Self.gitLocalConfigToken(in: repoPath) {
            return localToken
        }

        return ""
    }

    /// 解析 .env 文件的 GITHUB_TOKEN 或 GH_TOKEN 行。
    private static func readEnvFileToken(at path: String) -> String? {
        guard let content = try? String(contentsOfFile: path, encoding: .utf8) else { return nil }
        for line in content.components(separatedBy: .newlines) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard !trimmed.hasPrefix("#") else { continue }          // 跳过注释
            if trimmed.hasPrefix("GITHUB_TOKEN=") {
                return String(trimmed.dropFirst("GITHUB_TOKEN=".count))
            }
            if trimmed.hasPrefix("GH_TOKEN=") {
                return String(trimmed.dropFirst("GH_TOKEN=".count))
            }
        }
        return nil
    }

    /// 从项目级 git config 读 github.token。
    /// 用户只需在项目目录执行：`git config github.token ghp_xxx`
    private static func gitLocalConfigToken(in repoPath: String) -> String? {
        guard let raw = GitProcess.run(["config", "--local", "github.token"], in: repoPath) else {
            return nil
        }
        let token = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return token.isEmpty ? nil : token
    }

    /// 通过 `gh auth token` 拿 gh CLI 缓存的 token。
    /// 先查 PATH，再查常见安装路径，兼容 Intel 和 Apple Silicon。
    private static func ghAuthToken() -> String? {
        let candidates: [String] = {
            // 1. PATH 中找到的 gh
            if let fromPath = Self.findInPATH("gh") { return [fromPath] }
            // 2. 常见安装路径
            return [
                "/opt/homebrew/bin/gh",
                "/usr/local/bin/gh",
                "\(NSHomeDirectory())/.local/bin/gh",
            ]
        }()

        for ghPath in candidates {
            let url = URL(fileURLWithPath: ghPath)
            guard FileManager.default.isExecutableFile(atPath: ghPath) else { continue }
            let result = ProcessRunner.capture(
                executable: url,
                arguments: ["auth", "token"],
                timeout: ProcessRunner.lookupTimeout
            )
            guard result.succeeded else { continue }
            let token = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            if !token.isEmpty { return token }
        }
        return nil
    }

    /// 从 PATH 环境变量中找可执行文件。
    private static func findInPATH(_ name: String) -> String? {
        let pathEnv = ProcessInfo.processInfo.environment["PATH"] ?? ""
        for dir in pathEnv.components(separatedBy: ":") where !dir.isEmpty {
            let full = (dir as NSString).appendingPathComponent(name)
            if FileManager.default.isExecutableFile(atPath: full) {
                return full
            }
        }
        return nil
    }

    /// 通过 `git credential fill` 从系统钥匙串获取 github.com 的 token。
    private static func gitCredentialToken() -> String? {
        // A credential helper can sit waiting on a prompt that never comes, so
        // this needs a deadline as much as it needs its pipes drained.
        let result = ProcessRunner.capture(
            executable: URL(fileURLWithPath: "/usr/bin/git"),
            arguments: ["credential", "fill"],
            standardInput: "protocol=https\nhost=github.com\n\n",
            timeout: ProcessRunner.lookupTimeout
        )
        guard result.succeeded else { return nil }
        for line in result.stdout.components(separatedBy: .newlines) where line.hasPrefix("password=") {
            return String(line.dropFirst("password=".count)).trimmingCharacters(in: .whitespaces)
        }
        return nil
    }

    private lazy var terminalCoordinator: TerminalCoordinator = {
        let tc = TerminalCoordinator(config: config, activeSplitContainer: { [weak self] in
            self?.tabCoordinator.dashboardVC?.activeSplitContainer
        })
        tc.delegate = self
        tc.runtimeBackend = runtimeBackend
        // Tab mode shows one pane at a time through the zoom already.
        tc.refusesZoom = { [weak self] in
            guard let dashboard = self?.tabCoordinator.dashboardVC, dashboard.wantsPaneTabFocus else { return nil }
            return dashboard.isCompactActive
                ? "zoom is off in a narrow window: the panes are tabs"
                : "zoom is off while the Browser is shown: the panes are tabs (hide the Browser with ⇧⌘B)"
        }
        return tc
    }()

    // Tab/workspace management
    lazy var tabCoordinator: TabCoordinator = {
        let tc = TabCoordinator(config: config)
        tc.delegate = self
        tc.terminalCoordinator = terminalCoordinator
        _ = channelWiring
        tc.statusAggregator = statusAggregator
        tc.runtimeBackend = runtimeBackend
        tc.panelCoordinator = panelCoordinator
        tc.worktreeCreator = { [weak self] task, repoPath, agent, done in
            guard let self else { done(nil); return }
            // Failure also reaches onComplete (as nil), so it is the only callback.
            self.performWorktreeCreate(task: task, repoPath: repoPath, agentType: agent, reuseEnv: false) { path in
                if path != nil { WorktreeAgentTypeStore.shared.recordChoice(agent) }
                done(path)
            }
        }
        return tc
    }()

    // Auto-update
    private lazy var updateCoordinator: UpdateCoordinator = {
        let uc = UpdateCoordinator(config: config)
        uc.banner.delegate = uc
        return uc
    }()

    // Status detection
    private let statusAggregator = WorktreeStatusAggregator()
    /// Notices and status routes, wired once, before the tab coordinator.
    private lazy var channelWiring: Void = {
        // The island popping open with this pane's suggestion card already told
        // the user, better than a banner can — it carries the buttons. Only
        // while it is actually expanded: a collapsed pill has said nothing.
        NotificationManager.shared.isCardOnScreen = { [weak self] terminalID in
            guard let self, self.islandController.model.isOpened else { return false }
            return self.islandController.model.orders.contains { $0.terminalID == terminalID }
        }
        statusAggregator.delegate = self
        statusAggregator.seedLastActivity(persistedActivityMap())
        statusAggregator.onActivity = { [weak self] path, date in
            self?.recordWorktreeActivity(path, date)
        }
    }()

    private static let activityISO8601 = ISO8601DateFormatter()

    /// Persisted per-worktree last-activity times, parsed from config.
    private func persistedActivityMap() -> [String: Date] {
        var map: [String: Date] = [:]
        for (path, iso) in config.worktreeLastActivityAt {
            if let date = Self.activityISO8601.date(from: iso) { map[path] = date }
        }
        return map
    }

    /// Persist a worktree's advanced last-activity time (debounced via Config.save()).
    private func recordWorktreeActivity(_ path: String, _ date: Date) {
        let iso = Self.activityISO8601.string(from: date)
        config.worktreeLastActivityAt[path] = iso
        tabCoordinator.config.worktreeLastActivityAt[path] = iso
        // This fires on nearly every status change across every worktree, so a
        // raw `config.save()` here — Config is a value type, and `config` is a
        // snapshot from launch — reliably clobbered fields owned elsewhere
        // (split layouts chief among them). Route
        // through the shared sync instead of saving this stale copy directly.
        saveConfig()
    }

    convenience init() {
        let window = SeahelmWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1200, height: 800),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "seahelm"
        window.minSize = NSSize(width: 600, height: 400)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isOpaque = false
        window.backgroundColor = .clear

        // Set window appearance from config (already applied globally in main.swift)
        window.appearance = NSApp.appearance

        self.init(window: window)

        // Prevent macOS from creating duplicate windows via state restoration
        window.isRestorable = false

        if WindowStyling.shouldUseWindowFrameAutosave() {
            window.setFrameAutosaveName("SeahelmMainWindow")
        } else if let visibleFrame = NSScreen.main?.visibleFrame {
            let width = min(1200, visibleFrame.width * 0.9)
            let height = min(800, visibleFrame.height * 0.9)
            let x = visibleFrame.midX - (width / 2)
            let y = visibleFrame.midY - (height / 2)
            window.setFrame(NSRect(x: x, y: y, width: width, height: height), display: false)
        }
        window.delegate = self

        setupMenuShortcuts()
        // Before the layout: the fleet rows' line counts ask GitHub what has merged.
        MergedPRLookup.shared.resolveToken = { Self.resolveGitHubToken(repoPath: $0) }
        WorktreePRStore.shared.start()
        setupLayout()
        updateCoordinator.setup(config: config)
        SeahelmControlDataSource.updateHandler = { [weak self] install, done in
            guard let self else { done(.unavailable); return }
            self.updateCoordinator.runUnattended(install: install, done: done)
        }
        SeahelmControlDataSource.canvasOpenHandler = { [weak self] path in
            guard let self, let dashboard = self.tabCoordinator.dashboardVC else { return nil }
            guard let opened = dashboard.openForAgent(.file(path: path)) else { return nil }
            if opened.onScreen { self.showBrowser() }
            return opened.worktree
        }
        normalizeBackendAvailabilityIfNeeded()
        tabCoordinator.loadWorkspaces()

        NotificationCenter.default.addObserver(
            self, selector: #selector(handleNavigateToWorktree(_:)),
            name: .navigateToWorktree, object: nil
        )
        NotificationCenter.default.addObserver(
            self, selector: #selector(handleNotificationHistoryDidChange(_:)),
            name: .notificationHistoryDidChange, object: nil
        )
        NotificationCenter.default.addObserver(
            self, selector: #selector(handlePaneDidAcquireFocus(_:)),
            name: .paneDidAcquireFocus, object: nil
        )
        NotificationCenter.default.addObserver(
            self, selector: #selector(handleWorktreeLabelDidChange(_:)),
            name: .worktreeLabelDidChange, object: nil
        )
        handleNotificationHistoryDidChange(nil)
        setupIsland()
        setupSuggestionReveal()
        // Claude only reports rate limits through its statusline payload, so
        // the bridge that captures it has to be in place before the first poll.
        DispatchQueue.global(qos: .utility).async {
            ClaudeStatuslineBridgeInstaller.ensureInstalled()
        }
        usageSummaryStore.onUpdate = { [weak self] claude, codex in
            let used = [claude.rateLimit?.usedPercent, codex.rateLimit?.usedPercent].compactMap { $0 }.max()
            self?.islandController.model.setUsageReadouts(
                UsageSummaryFormatter.readouts(claude: claude, codex: codex)
            )
        }
        usageSummaryStore.start()
    }

    /// Sync split layouts from TerminalCoordinator before saving config.
    /// Config is a value type — without syncing, saves here overwrite
    /// splitLayouts written by TerminalCoordinator with stale data.
    private func saveConfig() {
        // Sync fields that TabCoordinator may have updated independently
        config.workspacePaths = tabCoordinator.config.workspacePaths
        config.cardOrder = tabCoordinator.config.cardOrder
        config.worktreeStartedAt = tabCoordinator.config.worktreeStartedAt
        config.selectedWorktreePath = tabCoordinator.config.selectedWorktreePath
        config.splitLayouts = terminalCoordinator.config.splitLayouts
        // Chrome layout is owned here — push into TabCoordinator so its saves
        // don't clobber sidebar_collapsed / sidebar_active_pane with defaults.
        tabCoordinator.config.sidebarWidth = config.sidebarWidth
        tabCoordinator.config.sidebarCollapsed = config.sidebarCollapsed
        tabCoordinator.config.sidebarActivePane = config.sidebarActivePane
        tabCoordinator.config.browserWidth = config.browserWidth
        // The terminal coordinator saves its own copy on every split; one
        // still holding launch-time chrome values would write them back.
        terminalCoordinator.config.sidebarWidth = config.sidebarWidth
        terminalCoordinator.config.sidebarCollapsed = config.sidebarCollapsed
        terminalCoordinator.config.sidebarActivePane = config.sidebarActivePane
        terminalCoordinator.config.browserWidth = config.browserWidth
        config.save()
    }

    // MARK: - Menu Shortcuts

    private func setupMenuShortcuts() {
        NSApp.mainMenu = MenuBuilder.buildMainMenu(target: self)
    }

    /// Resolve the runtime backend (seahelmd, else local fallback) off the main thread
    /// — the version probe spawns a process — then push it to the coordinators.
    /// `runtimeBackend` starts optimistically at "seahelmd" so any restore that races
    /// this resolution attaches persistent sessions; the async pass only ever
    /// downgrades to "local" when seahelmd is genuinely unavailable/unsupported.
    private func normalizeBackendAvailabilityIfNeeded() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let resolution = SeahelmdLocator.resolveBackend()
            DispatchQueue.main.async {
                guard let self else { return }
                self.runtimeBackend = resolution.backend
                self.tabCoordinator.runtimeBackend = resolution.backend
                self.terminalCoordinator.runtimeBackend = resolution.backend
                if let warning = resolution.warning {
                    let alert = NSAlert()
                    alert.messageText = "Backend Fallback Activated"
                    alert.informativeText = "\(warning)\nCurrent backend: \(resolution.backend)."
                    alert.alertStyle = .warning
                    alert.addButton(withTitle: "OK")
                    alert.runModal()
                }
            }
        }
    }

    /// Open Settings over the center panel, preserving the terminal underneath.
    func showSettingsPage(_ page: String) {
        showSettings()
        settingsViewController?.selectPage(page)
    }

    @objc func showSettings() {
        guard let dashboard = dashboardVC else { return }
        if settingsViewController != nil {
            window?.makeKeyAndOrderFront(nil)
            return
        }
        let settings = SettingsViewController(config: config)
        settings.settingsDelegate = self
        settingsViewController = settings
        dashboard.showCenterOverlay(settings.view, title: "Settings", onDismiss: { [weak self] in
            self?.settingsViewController?.commitPendingEdits()
            self?.settingsViewController = nil
        })
        window?.makeKeyAndOrderFront(nil)
    }

    /// Keep the menu shortcut, with all pairing controls in Settings.
    @objc func showPairing() {
        showSettingsPage("pairing")
    }

    @objc func showNewBranchDialog() {
        // Cmd+N opens the island with `/new ` prefilled in its command field.
        islandController.openCommandBar(prefill: "/new ")
    }

    // MARK: - First Mate command shortcuts

    /// Open the island's command bar with a slash command prefilled. The island
    /// is the only command surface — the overview composer was removed, so these
    /// menu items and Cmd+N/Cmd+P all land in the same place.
    private func openHelmCockpit(prefill: String) {
        islandController.openCommandBar(prefill: prefill)
    }

    // MARK: - Menu actions (MenuBuilder)

    /// Fleet ▸ Status: the core's `/status`, in the island's command bar.
    @objc func showFleetStatus() { openHelmCockpit(prefill: "/status") }
    /// File ▸ Add Project: the folder picker the fleet's "+" opens.
    @objc func addProject() { tabCoordinator.addRepoViaOpenPanel(window: window) }
    @objc func showFleetPane() { selectChromePane(.firstMate) }
    @objc func showFilesPane() { selectChromePane(.files) }
    @objc func showSchedulesPane() { selectChromePane(.schedules) }
    @objc func toggleThemeFromMenu() { toggleThemeAppearance() }
    @objc func toggleCommandPaletteFromMenu() { toggleCommandPalette() }
    @objc func resetSplitRatioFromMenu() { resetSplitRatio() }
    @objc func selectNextWorktree() { selectAdjacentWorktree(forward: true) }
    @objc func selectPreviousWorktree() { selectAdjacentWorktree(forward: false) }
    /// Pane ▸ Zoom Pane: the focused pane full-bleed in its worktree, or back.
    /// ⇧⌘↩: zoom the focused pane — or, with the keyboard in the docked
    /// Browser (where zoom is off), fill the window with the Browser.
    @objc func toggleZoomFocusedPane() {
        if browserTakesZoomKey {
            toggleBrowserMaximized()
            return
        }
        _ = terminalCoordinator.zoomPane(targetStationId: nil, mode: "toggle")
    }

    /// The zoom key is the Browser's: it is laid out and has the keyboard.
    private var browserTakesZoomKey: Bool {
        guard let chrome = windowChrome, !compactActive, chromeState.browserVisible else { return false }
        return chrome.browserMaximized || dashboardVC?.keyboardIsInBrowser == true
    }

    /// The Browser fills the window in Terminal's place, or gives it back.
    /// Filling hands the Browser the keyboard: the terminal is out of sight.
    @objc func toggleBrowserMaximized() {
        guard let chrome = windowChrome, !compactActive, chromeState.browserVisible else { return }
        chrome.setBrowserMaximized(!chrome.browserMaximized)
    }
    @objc func reportIssue() { openGitHubIssue(title: "") }

    @objc func splitHorizontal() { splitFocusedPane(axis: .horizontal) }
    @objc func splitVertical() { splitFocusedPane(axis: .vertical) }

    /// ⇧⌘B and the window's top-right toggle: show or hide the Browser column
    /// for the selected worktree (each keeps its own, `BrowserTabStore`).
    /// In compact the column is not laid out, so this opens or closes the
    /// drawer instead and leaves the stored preference alone. Showing it never
    /// moves the keyboard: the terminal keeps focus.
    @objc func toggleBrowser() {
        guard let chrome = windowChrome else { return }
        if compactActive {
            chrome.setBrowserDrawerOpen(!chrome.browserDrawerOpen)
            return
        }
        chromeState.toggleBrowser()
        dashboardVC?.recordBrowserVisible(chromeState.browserVisible)
        if chromeState.browserVisible { growWindowForBrowser() }
        applyChromeState(animated: false)
    }

    /// The selected worktree changed: its own Browser setting takes the
    /// column. Unlike the toggle this never grows the window — the column
    /// takes its room from Terminal (`BrowserFit.columnWidth`). In compact the
    /// column is not laid out; the stored state waits for a wide window.
    private func adoptSelectedBrowserVisibility(_ visible: Bool) {
        guard chromeState.browserVisible != visible else { return }
        chromeState.browserVisible = visible
        applyChromeState(animated: false)
    }

    /// Bring the Browser on screen (content was opened into it): the column,
    /// or in compact the drawer. Leaves it alone when it is already showing.
    func showBrowser() {
        guard let chrome = windowChrome, !chrome.isBrowserShown else { return }
        toggleBrowser()
    }

    /// Take the Browser off screen (its last tab was closed): the column, or
    /// in compact the drawer. Leaves it alone when it is already hidden.
    func hideBrowser() {
        guard let chrome = windowChrome, chrome.isBrowserShown else { return }
        toggleBrowser()
    }

    /// Showing Browser in a window too narrow for it: grow the window first,
    /// within the screen, keeping it on screen; whatever is still missing comes
    /// out of Terminal and then Browser (`BrowserFit.columnWidth`).
    private func growWindowForBrowser() {
        guard let window, let screen = window.screen ?? NSScreen.main else { return }
        let fleet: CGFloat = chromeState.isCollapsed
            ? 0
            : ChromeLayoutMetrics.clampWidth(chromeState.width, windowWidth: window.frame.width)
        let visible = screen.visibleFrame
        let target = BrowserFit.windowWidth(current: window.frame.width, maxWidth: visible.width,
                                            fleetWidth: fleet, browserWidth: chromeState.browserWidth)
        guard target > window.frame.width + 0.5 else { return }
        var frame = window.frame
        frame.size.width = target
        if frame.maxX > visible.maxX { frame.origin.x = max(visible.minX, visible.maxX - frame.width) }
        window.setFrame(frame, display: true, animate: false)
    }

    /// ⌘B — chrome collapse is the only layout collapse signal.
    @objc func toggleChromeCollapsed() {
        chromeState.toggleCollapsed()
        recordUserSidebarCollapse()
        applyChromeState(animated: true)
    }

    /// The live collapse becomes the stored preference — except in compact, where
    /// the left column is a drawer: opening it to pick a row and having the pick
    /// slide it shut must not decide what the window looks like once it is wide
    /// again. Before this, one trip through the drawer stored "collapsed" and a
    /// widened window kept the fleet hidden for good.
    private func recordUserSidebarCollapse() {
        guard !compactActive else { return }
        userSidebarCollapsed = chromeState.isCollapsed
    }

    /// Cmd+Esc / Cmd+E: leave the focused terminal chrome for the fleet list.
    func navigateBack() {
        tabCoordinator.switchToTab(0)
        toggleChromeCollapsed()
    }

    func setChromeCollapsed(_ collapsed: Bool) {
        guard chromeState.isCollapsed != collapsed else {
            dashboardVC?.adoptChromeCollapse(collapsed, activePane: chromeState.activePane)
            return
        }
        chromeState.setCollapsed(collapsed)
        recordUserSidebarCollapse()
        applyChromeState(animated: true)
    }

    /// Header / keymap pane icons — uses `selectPane` (re-click collapses).
    func selectChromePane(_ pane: ChromeLeftPane) {
        chromeState.selectPane(pane)
        recordUserSidebarCollapse()
        applyChromeState(animated: true)
    }

    private func applyChromeState(animated: Bool) {
        windowChrome?.applyState(chromeState, animated: animated)
        positionStandardWindowButtons()
        dashboardVC?.adoptChromeCollapse(chromeState.isCollapsed,
                                         activePane: chromeState.activePane,
                                         animated: animated)
        refreshChromeWorktreeContextEnabled()
        refreshRegionAvailability()
        persistChromeLayout()
        // Collapse swaps which header owns `Region.titlebar` — re-apply if focused.
        if regionFocus.current == .titlebar {
            applyRegionFocus()
        }
    }

    /// Apply chrome visuals without treating collapse as a new user preference write
    /// beyond whatever `userSidebarCollapsed` already holds.
    private func applyChromeVisual(animated: Bool) {
        windowChrome?.applyState(chromeState, animated: animated)
        positionStandardWindowButtons()
        dashboardVC?.adoptChromeCollapse(chromeState.isCollapsed,
                                         activePane: chromeState.activePane,
                                         animated: animated)
        refreshChromeWorktreeContextEnabled()
        refreshRegionAvailability()
        if regionFocus.current == .titlebar {
            applyRegionFocus()
        }
    }

    /// Write sidebar width / collapse / active pane into config.
    /// Collapse persistence is the user preference, not compact's forced state.
    private func persistChromeLayout() {
        var changed = false
        if abs(chromeState.width - config.sidebarWidth) > 0.5 {
            config.sidebarWidth = chromeState.width
            changed = true
        }
        if config.sidebarCollapsed != userSidebarCollapsed {
            config.sidebarCollapsed = userSidebarCollapsed
            changed = true
        }
        if let pane = chromeState.activePane, config.sidebarActivePane != pane.rawValue {
            config.sidebarActivePane = pane.rawValue
            changed = true
        }
        if abs(config.browserWidth - chromeState.browserWidth) > 0.5 {
            config.browserWidth = chromeState.browserWidth
            changed = true
        }
        guard changed else { return }
        saveConfig()
    }

    // MARK: - Compact mode (narrow window)

    private func scheduleCompactEvaluation() {
        compactEvaluateWorkItem?.cancel()
        let work = DispatchWorkItem { [weak self] in
            self?.evaluateCompactMode()
        }
        compactEvaluateWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05, execute: work)
    }

    private func evaluateCompactMode() {
        let width = window?.contentView?.bounds.width
            ?? window?.frame.width
            ?? 0
        guard width > 0 else { return }
        let next = CompactMode.shouldBeActive(width: width, currentlyActive: compactActive)
        guard next != compactActive else { return }
        let entered = next && !compactActive
        let exited = !next && compactActive
        compactActive = next
        dashboardVC?.setCompactActive(next)
        if entered {
            // Float first so the enter-collapse (if any) overlays instead of
            // pushing — terminal width stays put and skips the pinHeight suppress.
            windowChrome?.setFloatsSidebarOverTerminal(true)
            if !chromeState.isCollapsed {
                chromeState.setCollapsed(true)
                applyChromeVisual(animated: true)
            } else {
                // Already collapsed: still force a grid sync — zoom + strip may
                // have changed the visible leaf's frame under a prior pin.
                scheduleSurfaceSyncAfterResize()
            }
        } else if exited {
            // Leave float before restoring push layout / preferred collapse.
            windowChrome?.setFloatsSidebarOverTerminal(false)
            if chromeState.isCollapsed != userSidebarCollapsed {
                chromeState.setCollapsed(userSidebarCollapsed)
                applyChromeVisual(animated: true)
            } else {
                scheduleSurfaceSyncAfterResize()
            }
        }
    }

    private func refreshChromeWorktreeContextEnabled() {
        let hasSelection = (dashboardVC?.isShowingFirstMateChat == true)
            || tabCoordinator.selectedPane != nil
            || !(dashboardVC?.selectedWorktreeId.isEmpty ?? true)
        windowChrome?.setWorktreeContextEnabled(hasSelection)
    }

    // MARK: - Region focus (Tab cycle)

    /// Refresh which keyboard regions exist for the current chrome / split layout.
    /// Order is canonical: panes → dashboard → sidebar → titlebar(header) → helm.
    func refreshRegionAvailability() {
        var regions: [Region] = []
        let hasSplit = tabCoordinator.dashboardVC?.activeSplitContainer != nil
        if hasSplit {
            regions.append(.panes)
        } else {
            regions.append(.dashboard)
        }
        if !chromeState.isCollapsed {
            regions.append(.sidebar)
        }
        // Chrome headers always present — `titlebar` maps to header icon strip.
        regions.append(.titlebar)
        regions.append(.helm)
        regionFocus.setAvailable(regions)
    }

    /// Translate `regionFocus.current` into first-responder + highlights.
    func applyRegionFocus() {
        let current = regionFocus.current
        windowChrome?.setTitlebarRegionFocused(current == .titlebar)

        guard let current else { return }
        switch current {
        case .titlebar:
            // Header focus handled above.
            break
        case .sidebar, .dashboard:
            dashboardVC?.enterDashboardNavigation()
        case .panes:
            dashboardVC?.activateInitialSplit()
        case .helm:
            islandController.openCommandBarFocused()
        }
    }

    /// Advance / reverse the outer region Tab cycle and apply focus.
    func cycleKeyboardRegion(forward: Bool) {
        refreshRegionAvailability()
        if forward { regionFocus.next() } else { regionFocus.prev() }
        applyRegionFocus()
    }

    /// Cmd+P — the command palette. The island already *is* a focusable overlay
    /// panel with a command field, so this opens that rather than introducing a
    /// second floating surface. Pressing it again closes it.
    func toggleCommandPalette() {
        if islandController.isCommandBarOpen {
            islandController.closeCommandBar()
        } else {
            islandController.openCommandBarFocused()
        }
    }

    @objc func closeCurrentTab() {
        // No-op: dashboard is always the only tab; individual project close is handled via dashboard UI.
    }

    /// Cmd+W: close focused pane if multiple panes, otherwise close tab. With
    /// the keyboard in the Browser, its tab on screen (`closeFocusedBrowserTab`).
    @objc func closePaneOrTab() {
        if tabCoordinator.dashboardVC?.closeFocusedBrowserTab() == true { return }
        if let tree = tabCoordinator.dashboardVC?.activeSplitContainer?.tree,
           tree.leafCount > 1 {
            closeFocusedPane()
        } else {
            closeCurrentTab()
        }
    }

    @objc func showKeyboardShortcuts() {
        dashboardVC?.toggleHelp()
    }

    @objc func openDocumentation() {
        let repositoryURL = URL(string: "https://github.com/\(UpdateCoordinator.repositoryOwner)/\(UpdateCoordinator.repositoryName)")!
        NSWorkspace.shared.open(repositoryURL)
    }

    private func openGitHubIssue(title: String) {
        let encodedTitle = title.addingPercentEncoding(
            withAllowedCharacters: .urlQueryAllowed) ?? title
        let urlString = "https://github.com/\(UpdateCoordinator.repositoryOwner)/\(UpdateCoordinator.repositoryName)/issues/new?title=\(encodedTitle)"
        if let url = URL(string: urlString) {
            NSWorkspace.shared.open(url)
        }
    }

    @objc func cleanOrphanSessions() {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            guard SeahelmdLocator.isAvailable else {
                DispatchQueue.main.async {
                    let alert = NSAlert()
                    alert.messageText = "seahelmd is not available"
                    alert.informativeText = "The session daemon is missing from this build, so there are no sessions to clean."
                    alert.runModal()
                }
                return
            }

            guard let self else { return }
            let activeSessionNames = self.activePaneSessionNamesForCleanup()
            let cleaned = SessionManager.cleanupOrphanSeahelmdSessions(activeSessionNames: activeSessionNames)

            DispatchQueue.main.async {
                let alert = NSAlert()
                alert.messageText = cleaned.isEmpty
                    ? "No orphan sessions found"
                    : "Cleaned \(cleaned.count) orphan session(s)"
                if cleaned.isEmpty {
                    alert.informativeText = "All seahelm sessions are attached to currently open panes."
                } else {
                    alert.informativeText = cleaned.joined(separator: "\n")
                }
                alert.runModal()
                self.handleNotificationHistoryDidChange(nil)
            }
        }
    }

    // MARK: - Layout

    private func setupLayout() {
        guard let contentView = window?.contentView else { return }

        setupNativeTitleBar()

        // Update banner (pinned to the window bottom, hidden by default)
        updateCoordinator.banner.translatesAutoresizingMaskIntoConstraints = false
        updateCoordinator.banner.isHidden = true
        contentView.addSubview(updateCoordinator.banner)

        backgroundEffectView.translatesAutoresizingMaskIntoConstraints = false
        backgroundEffectView.state = .followsWindowActiveState
        contentView.addSubview(backgroundEffectView, positioned: .below, relativeTo: nil)

        // Content container fills the window (status bar removed for immersive chrome).
        contentContainer.wantsLayer = true
        contentContainer.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(contentContainer)

        NSLayoutConstraint.activate([
            backgroundEffectView.topAnchor.constraint(equalTo: contentView.topAnchor),
            backgroundEffectView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            backgroundEffectView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            backgroundEffectView.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),

            updateCoordinator.banner.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            updateCoordinator.banner.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            updateCoordinator.banner.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),

            contentContainer.topAnchor.constraint(equalTo: contentView.topAnchor),
            contentContainer.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            contentContainer.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            contentContainer.bottomAnchor.constraint(equalTo: updateCoordinator.banner.topAnchor),
        ])

        // Window hover tracking for arc block styling
        setupWindowHoverTracking(contentView: contentView)

        // Create dashboard — single permanent LeftRight layout
        let dashboard = DashboardViewController()
        dashboard.dashboardDelegate = self
dashboard.stationManager = terminalCoordinator.stationManager
        dashboard.splitContainerDelegate = self
        dashboardVC = dashboard
        tabCoordinator.dashboardVC = dashboard
        setupFirstMate(dashboard)

        // Every command entry point in the dashboard (n, `/ @ #`, Cmd+N) opens the
        // island's command bar — the fleet column has no composer of its own.
        dashboard.onRequestCommandBar = { [weak self] prefill in
            guard let self else { return }
            if prefill.isEmpty {
                self.islandController.openCommandBarFocused()
            } else {
                self.islandController.openCommandBar(prefill: prefill)
            }
        }

        dashboard.onEnterTerminal = { [weak self] in
            // Drilling into a terminal collapses the chrome sidebar (INSERT).
            self?.setChromeCollapsed(true)
        }
        dashboard.onRequestToggleChromeCollapse = { [weak self] in
            self?.toggleChromeCollapsed()
        }
        dashboard.onRequestSetChromeCollapsed = { [weak self] collapsed in
            self?.setChromeCollapsed(collapsed)
        }
        dashboard.onRequestSelectChromePane = { [weak self] pane in
            self?.selectChromePane(pane)
        }
        // Schedules speak First Mate's language, as the island does.
        dashboard.schedulesVC.languageProvider = { [weak self] in
            guard let self else { return .english }
            return self.tabCoordinator.firstMate.language.map { IslandLanguage.fromCode($0) }
                ?? self.configuredIslandLanguage
        }
        dashboard.schedulesVC.onTurnOnFirstMate = { [weak self] in self?.tabCoordinator.firstMate.turnOn() }
        // File / changelog overlays reuse the chrome terminal title (no second header).
        dashboard.onCenterOverlayTitleChange = { [weak self] title in
            guard let self else { return }
            self.windowChrome?.setOverlayTitle(title)
            self.updateTitleBar()
        }
        dashboard.configureFirstMateChat(islandModel: islandController.model)
        dashboard.onFirstMateChatModeChange = { [weak self] on in
            guard let self else { return }
            self.windowChrome?.setFirstMateMode(on)
            self.updateTitleBar()
            self.refreshChromeWorktreeContextEnabled()
            if on {
                self.refreshIslandFirstMate()
                self.refreshIslandConversation()
            }
        }
        // The compact pane tab strip lives on the chrome header row.
        dashboard.paneStripProvider = { [weak self] in self?.windowChrome?.paneStrip }
        dashboard.onHoistedStripsChange = { [weak self] mode in
            self?.windowChrome?.setHoistedStrips(mode)
        }
        // Keep chrome header icon tint in sync when dashboard changes side.
        dashboard.onActiveToolChanged = { [weak self] pane in
            guard let self else { return }
            if let pane {
                self.chromeState.setActivePane(pane)
            }
            self.windowChrome?.applyState(self.chromeState, animated: false)
        }
        dashboard.onRequestNewWorktree = { [weak self] in
            // Opens the Island's command line with `/new ` prefilled.
            self?.tabCoordinator.dashboardVC?.startNewCommand()
        }
        dashboard.onAddWorktreeToProject = { [weak self] project, rect, anchor in
            self?.presentAddWorktreePopover(project: project, rect: rect, anchor: anchor)
        }
        dashboard.onRequestAddRepo = { [weak self] in
            self?.tabCoordinator.addRepoViaOpenPanel(window: self?.window)
        }
        embedChromeShell(dashboard: dashboard)
        updateTitleBar()

        applyWindowBackgroundStyle()
        positionStandardWindowButtons()

        // Land in the restored chrome layout (sidebar collapse + active pane).
        // Deferred so hosts are mounted before First Mate / files / changes open.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.applyChromeState(animated: false)
            if !self.chromeState.isCollapsed,
               self.chromeState.activePane == .firstMate || self.chromeState.activePane == nil {
                self.dashboardVC?.activateInitialSplit()
            }
        }
    }

    /// The "+" on a fleet project header: an anchored create form for that project.
    /// Same landing as the helm's `/worktree` — create, staff, enter the worktree.
    private func presentAddWorktreePopover(project: String, rect: NSRect, anchor: NSView) {
        guard let repoPath = tabCoordinator.repoPath(forProject: project) else { NSSound.beep(); return }
        let popover = NSPopover()
        let creator = AddWorktreePopoverController(project: project)
        // No base picker: worktrees always branch off the repo's main line, which
        // is what `performWorktreeCreate` picks when no base is passed.
        creator.onCreate = { [weak self, weak popover, weak creator] task, agentType in
            self?.performWorktreeCreate(
                task: task, repoPath: repoPath, agentType: agentType, reuseEnv: false,
                onError: { message in creator?.reportFailure(message) }
            ) { path in
                guard let path else { return }
                WorktreeAgentTypeStore.shared.recordChoice(agentType)
                popover?.performClose(nil)
                self?.dashboardVC?.commitWorktreeSelection(path: path)
            }
        }
        popover.contentViewController = creator
        popover.behavior = .transient
        popover.delegate = self
        dashboardVC?.setFleetRenderPaused(true)
        popover.show(relativeTo: rect, of: anchor, preferredEdge: .maxY)
    }

    /// A task in a folder project: seahelm-core starts the agent with the task
    /// in a new pane in the folder (`worktree.create` answers `folder: true`)
    /// and announces the pane, which `adoptCoreSession` files as a new split
    /// in the folder's tree. Called off the main thread.
    private func performFolderTask(task: String, folder: String, agentType: AgentType,
                                   onError: ((String) -> Void)?, onComplete: ((String?) -> Void)?) {
        let reply = CoreSocketClient.call("worktree.create",
                                          ["repo_path": folder, "prompt": task, "agent_type": agentType.rawValue],
                                          timeout: 30)
        DispatchQueue.main.async {
            switch reply {
            case .success(let result):
                let path = (result["worktree_path"] as? String) ?? folder
                WorktreeAgentTypeStore.shared.recordChoice(agentType)
                onComplete?(path)
            case .failure(let failure):
                let message: String
                switch failure {
                case .rpc(_, let m): message = m
                case .unreachable: message = "seahelm-core is not running"
                case .malformed: message = "seahelm-core gave an unreadable answer"
                }
                NSLog("[MainWindowController] Folder task in \(folder) failed: \(message)")
                onError?(message)
                onComplete?(nil)
            }
        }
    }

    /// Creates a worktree off the main thread. `onComplete` fires on the main
    /// thread with the new worktree's path on success, or nil on failure —
    /// lets the caller (e.g. the Helm cockpit) drop its loading state and
    /// dismiss once the new tab is ready.
    private func performWorktreeCreate(task: String, repoPath: String, agentType: AgentType, reuseEnv: Bool,
                                       onError: ((String) -> Void)? = nil,
                                       onComplete: ((String?) -> Void)? = nil) {
        let currentPath = tabCoordinator.selectedPane?.worktreePath
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            if WorktreeCreator.runsTasksInPlace(repoPath: repoPath) {
                self.performFolderTask(task: task, folder: repoPath, agentType: agentType,
                                       onError: onError, onComplete: onComplete)
                return
            }
            let branches = WorktreeCreator.listBranches(repoPath: repoPath)
            let base = ProjectBaseBranchStore.shared.defaultBaseBranch(
                forRepoOrWorktree: repoPath,
                branches: branches
            )
            do {
                let branchName = WorktreeCreator.branchName(fromTaskDescription: task, existingBranches: branches)
                let info = try WorktreeCreator.createWorktree(repoPath: repoPath, branchName: branchName, baseBranch: base)
                if agentType == .antigravity {
                    AntigravityTrust.trust(info.path)
                }
                WorktreeAgentTypeStore.shared.set(agentType, forWorktree: info.path)
                WorktreeTaskStore.shared.set(task, forWorktree: info.path)
                if reuseEnv, let currentPath { WorktreeCreator.copyEnvironmentFiles(from: currentPath, to: info.path) }
                // Bare launch only — never put the task on the seahelmd-typed
                // command line. That truncates mid-quote and leaves bash stuck;
                // Claude never starts. Suggest guidance comes from seahelm-core
                // as the SessionStart hook's added context.
                // The repo's `.seahelm/setup.sh`, if it has one, runs first in
                // the same pane and gates the agent on its success.
                let setup = WorktreeSetupHook.setupCommand(worktreePath: info.path, repoPath: repoPath)
                if let agentCommandLine = WorktreeSetupHook.launchLine(
                    setup: setup, agent: agentType.bareLaunchCommand()) {
                    let paneSessionKey = SessionManager.persistentSessionName(for: info.path)
                    let backend = self.runtimeBackend
                    // `seahelmd run` blocks until the (long-lived) agent exits, so spawn the
                    // session on a detached thread and wait only until it exists —
                    // otherwise handleNewBranch + onComplete below would never run and
                    // the cockpit would spin forever.
                    DispatchQueue.global(qos: .userInitiated).async {
                        SessionManager.createDetachedSession(
                            name: paneSessionKey, backend: backend,
                            cwd: info.path, agentCommandLine: agentCommandLine
                        )
                    }
                    _ = SessionManager.waitUntilSessionExists(
                        name: paneSessionKey, backend: backend, timeoutSeconds: 5.0)
                }
                let path = info.path
                let brief = task
                let launchedAgent = agentType
                DispatchQueue.main.async {
                    self.tabCoordinator.handleNewBranch(info: info, repoPath: repoPath)
                    if setup != nil {
                        // The agent starts only after the setup, which can take minutes.
                        InitialAgentTaskDelivery.schedule(
                            task: brief, worktreePath: path, expectedAgent: launchedAgent,
                            retryInterval: WorktreeSetupHook.briefRetryInterval,
                            maxAttempts: Int(WorktreeSetupHook.briefWait / WorktreeSetupHook.briefRetryInterval))
                    } else {
                        InitialAgentTaskDelivery.schedule(
                            task: brief, worktreePath: path, expectedAgent: launchedAgent)
                    }
                    onComplete?(path)
                }
            } catch {
                DispatchQueue.main.async {
                    NSSound.beep()
                    onError?(error.localizedDescription)
                    onComplete?(nil)
                }
            }
        }
    }

    /// What `/task` lists and `/task #x` / `/return @branch` resolve against —
    /// every worktree, not just the staffed ones, so an idle tree is still
    /// reachable and still sweepable. Both surfaces read this, which is what
    /// keeps their numbering identical.
    /// Autocomplete data for the Helm command line.
    /// `/` commands · `@` repos and worktrees · `#` pane handles.
    private func helmMenuItems(trigger: Character, query: String) -> [(name: String, desc: String)] {
        let index = fleetIndex()
        let pool: [(name: String, desc: String)]
        switch trigger {
        case "/":
            pool = CommandSpecs.menu
        case "@":
            let repos = index.repos.map { ($0.name, "repo · \($0.path)") }
            let worktrees = index.worktrees.map { wt in
                (String(index.label(for: wt).dropFirst()), "worktree · \(wt.repo)")
            }
            pool = repos + worktrees
        case "#":
            // Stable handles — the same numbers the pane rows and `/status` show.
            pool = index.panes.compactMap { pane in pane.handle.map { (pane, $0) } }
                .sorted { $0.1 < $1.1 }
                .map { pane, handle in
                    ("\(handle)", "\(pane.status.icon) \(pane.project)/\(pane.branch) · \(pane.title)")
                }
        default:
            pool = []
        }
        guard !query.isEmpty else { return pool }
        return pool.filter { $0.name.lowercased().contains(query) }
    }

    /// Outcome of an async Helm command, reported back so the caller can drop its
    /// loading spinner and react.
    enum HelmCommandOutcome {
        case navigated   // moved to a new tab (e.g. /new)
        case presented   // dropped an order card (e.g. /remove)
        case failed      // error
    }

    /// Submit a Helm command. Returns `true` if it kicked off async work (so the
    /// caller shows a loading spinner); `onOutcome` then fires when the work
    /// completes — `.navigated` for a new worktree, `.presented` for return
    /// cards, `.failed` on error. Synchronous commands run immediately and
    /// return `false`.
    @discardableResult
    func submitBridgeCommand(_ text: String, onOutcome: ((HelmCommandOutcome) -> Void)? = nil) -> Bool {
        enum Kind { case new, sweep, other }
        // `/new` makes a worktree; the language is the core's, so only that
        // much is read here, to know what the spinner waits for.
        let kind: Kind = text.trimmingCharacters(in: .whitespaces).hasPrefix("/new ") ? .new : .other
        var replies = 0
        routeCommand(text) { [weak self] reply in
            guard let self else { return }
            replies += 1
            // The dashboard is the desktop's listing; text replies are for the
            // surfaces that have nothing else to show.
            if reply.showsOverview { self.tabCoordinator.switchToTab(0) }
            if reply.isError { NSSound.beep() }
            if !reply.text.isEmpty { NSLog("[Helm] \(reply.text)") }
            if reply.presentsOnDesktop { self.presentCommandReply(reply) }
            switch kind {
            case .new:
                if reply.isError { onOutcome?(.failed) } else if replies >= 2 { onOutcome?(.navigated) }
            case .sweep:
                onOutcome?(reply.isError ? .failed : .presented)
            case .other:
                if reply.isError { onOutcome?(.failed) }
            }
        }
        return kind != .other
    }

    /// The desktop has no chat to read replies in; an outcome that carries
    /// something to act on — a PR link, a worktree held back — gets a sheet.
    private func presentCommandReply(_ reply: CommandReply) {
        guard let window else { return }
        let alert = NSAlert()
        alert.alertStyle = reply.isError ? .warning : .informational
        alert.messageText = reply.isError ? "Return did not finish" : "Return"
        alert.informativeText = reply.text
        let prLink = reply.text.split(whereSeparator: \.isWhitespace).map(String.init)
            .first { $0.hasPrefix("https://github.com/") && $0.contains("/pull/") }
        if prLink != nil { alert.addButton(withTitle: "Open PR") }
        alert.addButton(withTitle: "OK")
        alert.beginSheetModal(for: window) { response in
            guard let prLink, response == .alertFirstButtonReturn, let url = URL(string: prLink) else { return }
            NSWorkspace.shared.open(url)
        }
    }

    private func applyWindowBackgroundStyle() {
        guard let window else { return }
        let isDark = window.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let config = WindowStyling.glassBackgroundConfig(isDark: isDark)

        backgroundEffectView.material = config.material
        backgroundEffectView.blendingMode = config.blendingMode
        backgroundEffectView.isHidden = !config.enabled

        window.isOpaque = !config.enabled
        window.backgroundColor = config.enabled ? .clear : Theme.background
    }

    private func setupNativeTitleBar() {
        guard let window else { return }

        // Spanning NSTitlebarAccessoryViewController removed — column headers
        // live in WindowChromeController. Keep transparent fullSizeContentView
        // titlebar so traffic lights can be reparented.
        window.toolbar = nil

        DispatchQueue.main.async { [weak self] in
            self?.positionStandardWindowButtons()
        }
    }

    // Fullscreen must hand the traffic lights back to the system titlebar,
    // otherwise they stay pinned in the sidebar header and lose the native
    // auto-hide / top-edge reveal / exit-fullscreen zoom behaviors.
    // (NSWindowDelegate — this controller is the window's delegate.)
    func windowWillEnterFullScreen(_ notification: Notification) {
        isWindowFullscreen = true
        restoreNativeWindowButtons()
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        isWindowFullscreen = false
        positionStandardWindowButtons()
        scheduleSurfaceSyncAfterResize()
    }

    /// What windowDidEndLiveResize does for a drag, for a window resized any
    /// other way: lift the sidebar-drag suppression and every split freeze and
    /// size each terminal to its view. Without it, going full screen after the
    /// sidebar had been dragged or collapsed (or after a split) left every
    /// terminal drawing at its old grid in the top-left of a larger pane, with
    /// stale pixels around it. Coalesced: a full-screen transition resizes the
    /// window on every frame, and the terminals should get one SIGWINCH.
    func scheduleSurfaceSyncAfterResize() {
        surfaceSyncAfterResize?.cancel()
        let work = DispatchWorkItem { [weak self] in
            self?.surfaceSyncAfterResize = nil
            GhosttyBridge.shared.resyncAfterWindowResize()
        }
        surfaceSyncAfterResize = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.surfaceSyncAfterResizeDelay, execute: work)
    }

    static let surfaceSyncAfterResizeDelay: TimeInterval = 0.2

    /// Return the traffic lights to the system titlebar so macOS manages them.
    private func restoreNativeWindowButtons() {
        guard let window, let home = nativeTrafficLightHome else { return }
        let buttons: [NSButton] = [.closeButton, .miniaturizeButton, .zoomButton]
            .compactMap { window.standardWindowButton($0) }
        for button in buttons where button.superview !== home {
            button.removeFromSuperview()
            home.addSubview(button)
        }
        // The titlebar view owns standard-button layout; poke it once.
        home.needsLayout = true
    }

    private func positionStandardWindowButtons() {
        guard let window, let chrome = windowChrome else { return }
        // Fullscreen: buttons belong to the system titlebar (native auto-hide
        // and top-edge reveal) — never steal them while fullscreen.
        guard !isWindowFullscreen else { return }
        guard let close = window.standardWindowButton(.closeButton),
              let mini = window.standardWindowButton(.miniaturizeButton),
              let zoom = window.standardWindowButton(.zoomButton)
        else {
            return
        }

        // Remember where the system put them before the first reparent.
        if nativeTrafficLightHome == nil, let home = close.superview,
           home.isDescendant(of: chrome.view) == false {
            nativeTrafficLightHome = home
        }

        let host = chrome.trafficLightHostView(collapsed: chromeState.isCollapsed)
        host.layoutSubtreeIfNeeded()

        let buttons = [close, mini, zoom]
        for button in buttons where button.superview !== host {
            button.removeFromSuperview()
            host.addSubview(button)
        }

        let spacing: CGFloat = 6
        var x: CGFloat = 0
        let hostHeight = host.bounds.height > 0 ? host.bounds.height : 14
        for button in buttons {
            let y = (hostHeight - button.frame.height) / 2
            button.setFrameOrigin(NSPoint(x: x, y: max(0, y)))
            x += button.frame.width + spacing
        }
    }

    private func setupWindowHoverTracking(contentView: NSView) {
        let area = NSTrackingArea(
            rect: .zero,
            options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        contentView.addTrackingArea(area)
        windowTrackingArea = area
    }

    override func mouseEntered(with event: NSEvent) {}

    override func mouseExited(with event: NSEvent) {}

    /// Embed `WindowChromeController` in `contentContainer` and slot dashboard hosts.
    private func embedChromeShell(dashboard: DashboardViewController) {
        if windowChrome == nil {
            let chrome = WindowChromeController()
            windowChrome = chrome
            chrome.view.translatesAutoresizingMaskIntoConstraints = false
            contentContainer.addSubview(chrome.view)
            NSLayoutConstraint.activate([
                chrome.view.topAnchor.constraint(equalTo: contentContainer.topAnchor),
                chrome.view.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
                chrome.view.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
                chrome.view.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor),
            ])

            userSidebarCollapsed = config.sidebarCollapsed
            chromeState = ChromeLayoutState(
                width: config.sidebarWidth,
                collapsed: config.sidebarCollapsed,
                activePane: ChromeLeftPane(rawValue: config.sidebarActivePane) ?? .firstMate,
                browserVisible: false,
                browserWidth: config.browserWidth
            )
            chrome.applyState(chromeState, animated: false)
            chrome.onToggleBrowser = { [weak self] in self?.toggleBrowser() }
            chrome.onBrowserShownChange = { [weak self] shown in
                self?.dashboardVC?.setBrowserVisible(shown)
            }
            chrome.onToggleBrowserMaximized = { [weak self] in self?.toggleBrowserMaximized() }
            chrome.onBrowserMaximizedChange = { [weak self] maximized in
                self?.dashboardVC?.setBrowserMaximized(maximized)
            }
            chrome.headerDelegate = self
            chrome.paneSharing = self
            chrome.onForkPane = { [weak self] in self?.forkOfferedPane() }
            chrome.onOpenFork = { [weak self] in self?.openForkOfFocusedPane() }
            chrome.onStateChange = { [weak self] state in
                self?.handleChromeStateChange(state)
            }
            chrome.onDismissFloatingSidebar = { [weak self] in
                self?.setChromeCollapsed(true)
            }
            chrome.setFloatsSidebarOverTerminal(compactActive)
        }

        // Keep dashboard.view in the window (below chrome) for first-responder
        // association and overlays (help). Content hosts live in chrome slots.
        if let chrome = windowChrome, dashboard.view.superview !== contentContainer {
            dashboard.view.translatesAutoresizingMaskIntoConstraints = false
            contentContainer.addSubview(dashboard.view, positioned: .below, relativeTo: chrome.view)
            NSLayoutConstraint.activate([
                dashboard.view.topAnchor.constraint(equalTo: contentContainer.topAnchor),
                dashboard.view.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
                dashboard.view.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
                dashboard.view.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor),
            ])
        }

        guard let chrome = windowChrome else { return }
        chrome.headerDelegate = self
        chrome.setSidebarContent(dashboard.navigatorHostView)
        chrome.setTerminalContent(dashboard.terminalHostView)
        chrome.setBrowserContent(dashboard.browserHostView)
        dashboard.browserHeaderProvider = { [weak chrome] in chrome?.browserTabsHeader }
        dashboard.onRequestShowBrowser = { [weak self] in self?.showBrowser() }
        dashboard.onRequestHideBrowser = { [weak self] in self?.hideBrowser() }
        dashboard.onSelectedBrowserVisibility = { [weak self] visible in
            self?.adoptSelectedBrowserVisibility(visible)
        }
        adoptSelectedBrowserVisibility(dashboard.selectedBrowserVisible)
        TerminalLinkOpener.browserRouter = { [weak dashboard] url in
            dashboard?.openWebInBrowser(url) ?? false
        }
        TerminalLinkOpener.browserAvailable = { [weak dashboard] in
            dashboard?.canOpenWebInBrowser ?? false
        }
        dashboard.syncBrowserToSelection()
        dashboard.setBrowserVisible(chrome.isBrowserShown)
        positionStandardWindowButtons()
        refreshChromeWorktreeContextEnabled()
        refreshRegionAvailability()
        evaluateCompactMode()
    }

    private func handleChromeStateChange(_ state: ChromeLayoutState) {
        let collapseChanged = state.isCollapsed != chromeState.isCollapsed
        let paneChanged = state.activePane != chromeState.activePane
        chromeState = state
        // Width drag only — collapse preference is owned by explicit toggles.
        persistChromeLayout()
        positionStandardWindowButtons()
        if collapseChanged || paneChanged {
            dashboardVC?.adoptChromeCollapse(state.isCollapsed, activePane: state.activePane)
        }
    }

    private func embedViewController(_ vc: NSViewController) {
        if let dashboard = vc as? DashboardViewController {
            embedChromeShell(dashboard: dashboard)
            return
        }

        for child in contentContainer.subviews {
            child.removeFromSuperview()
        }

        vc.view.translatesAutoresizingMaskIntoConstraints = false
        contentContainer.addSubview(vc.view)
        NSLayoutConstraint.activate([
            vc.view.topAnchor.constraint(equalTo: contentContainer.topAnchor),
            vc.view.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
            vc.view.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
            vc.view.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor),
        ])
    }

    private func updateTitleBar() {
        refreshIdleWorktreePaths()
        updateChromeTitle()
        updatePrimaryCapsuleNotification()
        // Panes load / auto-select land here — keep Files enablement in sync.
        refreshChromeWorktreeContextEnabled()
        refreshRegionAvailability()
    }

    /// Worktrees with no agent interaction for longer than this are treated as
    /// idle for the card-grid expander (overview navigator does not collapse them).
    private static let tabIdleCollapseInterval: TimeInterval = 8 * 3600

    private func refreshIdleWorktreePaths() {
        let selectedPath = tabCoordinator.selectedPane?.worktreePath
        let now = Date()
        var idle: Set<String> = []
        for entry in tabCoordinator.allWorktrees {
            let path = entry.info.path
            let isSelected = path == selectedPath
            let agent = Fleet.shared.pane(forWorktree: path)
            let lastActivity = statusAggregator.lastActivity(for: path) ?? agent?.startedAt
            let isIdle = lastActivity.map { now.timeIntervalSince($0) > Self.tabIdleCollapseInterval } ?? false
            if isIdle && !isSelected && !entry.info.isMainWorktree {
                idle.insert(path)
            }
        }
        tabCoordinator.dashboardVC?.updateFleetSummary(
            repos: tabCoordinator.workspaceManager.tabs.count,
            worktrees: tabCoordinator.allWorktrees.count,
            hidden: idle.count
        )
        tabCoordinator.dashboardVC?.idleWorktreePaths = idle
    }

    /// Click→title fast path: the clicked pane's live OSC title goes straight to
    /// the chrome header, synchronously with the focus click. The resolver path
    /// below still runs afterwards (via the focus delegate) and repaints with the
    /// full fallback chain, but it reads Fleet snapshots that trail the 2s
    /// poll — without this the title visibly lagged rapid pane switching.
    @objc private func handlePaneDidAcquireFocus(_ note: Notification) {
        guard let station = note.object as? Station else { return }
        let path = tabCoordinator.selectedPane?.worktreePath ?? ""
        // Prefer the live OSC title; on a fresh launch it hasn't arrived yet, so
        // fall back to the pane's persisted (last-known) title instead of leaving
        // the header stale.
        let persisted = station.persistedTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = PaneTitleResolver.displayOscTitle(station.oscTitle, worktreePath: path,
                                                      pwd: station.pwd)
            ?? (persisted?.isEmpty == false ? persisted : nil)
        guard let title else { return }
        let loc = station.hookLocation
        let away = PaneAwayIndicator.titleSuffix(
            filedWorktree: path,
            hookWorktree: loc?.worktreePath,
            hookCwd: loc?.cwd,
            hasHookLocation: loc != nil,
            pwd: station.pwd
        ) ?? ""
        windowChrome?.updateTerminalTitle(repo: "", pane: title + away)
        updateForkOffer(station: station)
    }

    // MARK: - Pane fork offer

    /// The pane the header's fork button would fork, while it is shown.
    private var forkOfferStationId: String?
    /// Worktree each pane was last forked into from the header, so a pane whose
    /// agent is still away does not keep offering the fork it just did.
    private var forkedInto: [String: String] = [:]

    /// Show the fork button when the focused pane's agent is working in another
    /// tracked worktree and its session can be forked.
    private func updateForkOffer(station: Station?) {
        updateForkedBadge(station: station)
        // Runs on every selection, focus change and title refresh: never wait
        // on the core here (a slow core froze worktree switching).
        guard let station, case .success(let plan) = tabCoordinator.forkPlan(stationId: station.id, askCore: false),
              forkedInto[station.id] != plan.destination.path else {
            forkOfferStationId = nil
            windowChrome?.updateForkTarget(nil)
            return
        }
        forkOfferStationId = station.id
        let name = plan.destination.branch.isEmpty
            ? URL(fileURLWithPath: plan.destination.path).lastPathComponent : plan.destination.branch
        windowChrome?.updateForkTarget("@" + name)
    }

    /// The pane the header's forked badge opens, while it is shown.
    private var forkedBadgeTarget: String?

    /// `⑂ #n` on a pane whose conversation was forked, for as long as the fork
    /// is in the fleet.
    private func updateForkedBadge(station: Station?) {
        guard let station, let fork = tabCoordinator.forkRecord(forStationId: station.id) else {
            forkedBadgeTarget = nil
            windowChrome?.updateForkedInto(title: nil, toolTip: nil)
            return
        }
        forkedBadgeTarget = fork.record.forkStationId
        windowChrome?.updateForkedInto(
            title: PaneFork.badgeTitle(handle: fork.handle),
            toolTip: PaneFork.badgeToolTip(handle: fork.handle, destinationName: fork.record.destinationName))
    }

    private func openForkOfFocusedPane() {
        guard let target = forkedBadgeTarget, tabCoordinator.revealPane(stationId: target) else {
            NSSound.beep()
            return
        }
    }

    private func forkOfferedPane() {
        guard let stationId = forkOfferStationId,
              case .success(let plan) = tabCoordinator.forkPlan(stationId: stationId) else {
            NSSound.beep()
            return
        }
        forkedInto[stationId] = plan.destination.path
        windowChrome?.updateForkTarget(nil)
        tabCoordinator.forkPane(stationId: stationId) { [weak self] result in
            if case .failure(let error) = result {
                NSLog("[Fork] pane \(stationId): \(error.message)")
                self?.forkedInto.removeValue(forKey: stationId)
                NSSound.beep()
            }
        }
    }

    /// Drive the terminal chrome header: `Repo · pane title`.
    private func updateChromeTitle() {
        guard let agent = tabCoordinator.selectedPane else {
            windowChrome?.updateTerminalTitle(repo: "", pane: "")
            return
        }
        let path = agent.worktreePath
        let info = Fleet.shared.pane(forWorktree: path)
        let repo = (info?.project).flatMap { $0.isEmpty ? nil : $0 }
            ?? tabCoordinator.repoName(forWorktree: path)

        let paneTitle: String
        let focusedPane: PaneInfo?
        let worktreePanes = Fleet.shared.panes(forWorktree: path)
        if let info, !worktreePanes.isEmpty {
            // Current (focused) pane, or the most-recently-active pane otherwise.
            let tree = terminalCoordinator.stationManager.tree(forPath: path)
            let representative = PaneTitleResolver.representativePane(
                focusedStationId: PaneTitleResolver.focusedStationId(in: tree),
                among: worktreePanes,
                fallback: info
            )
            focusedPane = representative
            paneTitle = PaneTitleResolver.title(for: representative)
        } else if let info {
            focusedPane = info
            paneTitle = PaneTitleResolver.title(for: info)
        } else {
            focusedPane = nil
            paneTitle = WorktreeTitleResolver.resolve(
                worktreePath: path,
                lastUserPrompt: "",
                branch: ""
            )
        }
        let away = focusedPane.flatMap { pane -> String? in
            let loc = pane.station?.hookLocation
            return PaneAwayIndicator.titleSuffix(
                filedWorktree: pane.worktreePath,
                hookWorktree: loc?.worktreePath,
                hookCwd: loc?.cwd,
                hasHookLocation: loc != nil,
                pwd: pane.station?.pwd ?? ""
            )
        } ?? ""
        windowChrome?.updateTerminalTitle(repo: repo, pane: paneTitle + away)
        updateForkOffer(station: focusedPane?.station)
        refreshHeaderMemory(sessionKey: focusedPaneSessionKey(worktreePath: path))
    }

    // MARK: - Header memory readout

    private static let headerMemoryTTL: TimeInterval = 5
    private let headerMemoryQueue = DispatchQueue(label: "seahelm.header-memory", qos: .utility)
    private var headerMemoryCache: [String: UInt64] = [:]
    private var headerMemoryProbedAt: [String: Date] = [:]
    private var headerMemoryInFlight: Set<String> = []

    private func focusedPaneSessionKey(worktreePath: String) -> String? {
        let tree = terminalCoordinator.stationManager.tree(forPath: worktreePath)
        guard let stationId = PaneTitleResolver.focusedStationId(in: tree) else { return nil }
        return StationRegistry.shared.station(forId: stationId)?.paneSessionKey
    }

    /// Paint the cached figure at once, then re-probe at most every
    /// `headerMemoryTTL` seconds. The probe forks `seahelmd list` and `ps`, so it runs
    /// off the main thread and is rate-limited — this is called on every title
    /// refresh, which includes the 5s chrome tick and every focus change.
    private func refreshHeaderMemory(sessionKey: String?) {
        guard let sessionKey, !sessionKey.isEmpty else {
            windowChrome?.updateTerminalMemory(nil)
            return
        }
        windowChrome?.updateTerminalMemory(headerMemoryCache[sessionKey])

        let last = headerMemoryProbedAt[sessionKey] ?? .distantPast
        guard Date().timeIntervalSince(last) >= Self.headerMemoryTTL,
              !headerMemoryInFlight.contains(sessionKey) else { return }
        headerMemoryInFlight.insert(sessionKey)
        headerMemoryProbedAt[sessionKey] = Date()

        headerMemoryQueue.async { [weak self] in
            let bytes = SeahelmdLocator.listOutput().flatMap {
                ProcessProbe.sessionResidentBytes(paneSessionKey: sessionKey, seahelmdListOutput: $0)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.headerMemoryInFlight.remove(sessionKey)
                guard let bytes else { return }
                self.headerMemoryCache[sessionKey] = bytes
                // Focus may have moved while the probe ran; painting then would
                // label the new pane with the old pane's number.
                guard let agent = self.tabCoordinator.selectedPane,
                      self.focusedPaneSessionKey(worktreePath: agent.worktreePath) == sessionKey
                else { return }
                self.windowChrome?.updateTerminalMemory(bytes)
            }
        }
    }



    // MARK: - Forwarding to TabCoordinator

    private func switchToTab(_ index: Int) {
        tabCoordinator.switchToTab(index)
    }

    private func confirmAndDeleteWorktree(_ info: WorktreeInfo) {
        terminalCoordinator.confirmAndDeleteWorktree(info, window: window)
    }

    private func worktreeDidDelete(_ info: WorktreeInfo) {
        tabCoordinator.worktreeDidDelete(info)
    }

    deinit {
        primaryCapsuleDismissWorkItem?.cancel()
        NotificationCenter.default.removeObserver(self, name: .navigateToWorktree, object: nil)
        NotificationCenter.default.removeObserver(self, name: .notificationHistoryDidChange, object: nil)
    }

    // MARK: - Split Pane Actions (forwarded to TerminalCoordinator)

    func splitFocusedPane(axis: SplitAxis) {
        terminalCoordinator.splitFocusedPane(axis: axis)
        dashboardVC?.refreshCompactPresentationIfNeeded()
    }

    func closeFocusedPane() {
        terminalCoordinator.closeFocusedPane()
        dashboardVC?.refreshCompactPresentationIfNeeded()
    }

    func moveFocus(_ axis: SplitAxis, positive: Bool) {
        // Tab mode presents the panes as a row of tabs. Beside the Browser
        // ⌘⌥←/→ walk the row and ⌘⌥↑/↓ have nowhere to go; compact, as
        // before the Browser, walks it with either axis.
        if let dashboard = tabCoordinator.dashboardVC, dashboard.wantsPaneTabFocus {
            if axis == .horizontal || dashboard.isCompactActive {
                dashboard.cyclePaneTab(forward: positive)
            }
            return
        }
        terminalCoordinator.moveFocus(axis, positive: positive)
    }

    func resizeSplit(_ axis: SplitAxis, delta: CGFloat) {
        terminalCoordinator.resizeSplit(axis, delta: delta)
    }

    func resetSplitRatio() {
        terminalCoordinator.resetSplitRatio()
    }

    /// Keyboard cycle through worktrees (Ctrl+Tab / Ctrl+Shift+Tab).
    func selectAdjacentWorktree(forward: Bool) {
        // Cycle in the order the fleet list is actually showing, so ⌃⇥ agrees with
        // the eye under every `WorktreeGroupingMode`. Discovery order is the fallback
        // for before the overview has rendered.
        let displayed = tabCoordinator.dashboardVC?.cruiseOrderPaths ?? []
        let paths = displayed.isEmpty ? tabCoordinator.allWorktrees.map(\.info.path) : displayed
        let current = tabCoordinator.selectedPane?.worktreePath
        guard let path = WorktreePathNavigation.adjacentPath(
            paths: paths, from: current, forward: forward
        ) else { return }
        tabCoordinator.cycleTab(toWorktree: path)
    }

}

// MARK: - NSPopoverDelegate

extension MainWindowController: NSPopoverDelegate {
    /// The create form is gone — let the fleet repaint with whatever landed while
    /// it was held.
    func popoverDidClose(_ notification: Notification) {
        dashboardVC?.setFleetRenderPaused(false)
    }
}

// MARK: - NSWindowDelegate

extension MainWindowController: NSWindowDelegate {
    func windowDidResize(_ notification: Notification) {
        positionStandardWindowButtons()
        scheduleCompactEvaluation()
        // A live drag ends in windowDidEndLiveResize; anything else (full
        // screen, the zoom button, a programmatic frame) has no end of its own.
        if window?.inLiveResize == false { scheduleSurfaceSyncAfterResize() }
    }

    func windowDidEnterFullScreen(_ notification: Notification) {
        scheduleSurfaceSyncAfterResize()
    }

    func windowDidBecomeKey(_ notification: Notification) {
        applyWindowBackgroundStyle()
        positionStandardWindowButtons()
    }

    func windowWillStartLiveResize(_ notification: Notification) {
        // Clears chrome-drag suppression so the grid can match the new window.
        GhosttyBridge.shared.beginLiveResize(pinHeight: false)
    }

    func windowDidEndLiveResize(_ notification: Notification) {
        GhosttyBridge.shared.endLiveResize()
        // Force a real grid sync now that suppression is cleared.
        for station in StationRegistry.shared.allStations() {
            station.syncSize()
        }
        positionStandardWindowButtons()
        compactEvaluateWorkItem?.cancel()
        evaluateCompactMode()
    }

    func windowDidChangeScreen(_ notification: Notification) {
        // Dragging between displays with different backing scales. The
        // view-level viewDidChangeBackingProperties handles visible panes,
        // but panes not yet in the hierarchy may miss it — resync all.
        for station in StationRegistry.shared.allStations() {
            station.syncContentScale()
            station.syncSize()
        }
    }

    func windowDidChangeEffectiveAppearance(_ notification: Notification) {
        applyWindowBackgroundStyle()
    }


    func windowShouldClose(_ sender: NSWindow) -> Bool {
        return QuitConfirmation.shouldQuit(for: sender)
    }

    func windowWillClose(_ notification: Notification) {
        CoreLink.shared.stop()
        closeAuxiliaryWindows()
        usageSummaryStore.stop()
        tabCoordinator.branchRefreshTimer?.invalidate()
        tabCoordinator.branchRefreshTimer = nil
        terminalCoordinator.cleanup()
    }

    /// Commit embedded settings before teardown.
    private func closeAuxiliaryWindows() {
        settingsViewController?.commitPendingEdits()
        settingsViewController = nil
    }

    func cleanupBeforeTermination() {
        CoreLink.shared.stop()
        usageSummaryStore.stop()
        tabCoordinator.branchRefreshTimer?.invalidate()
        tabCoordinator.branchRefreshTimer = nil
        // Flush a debounced First Mate preview so the saved selection matches
        // the highlighted row, then persist selection + chrome layout.
        dashboardVC?.flushPendingPreviewForPersistence()
        tabCoordinator.saveSelectedWorktree()
        config.selectedWorktreePath = tabCoordinator.config.selectedWorktreePath
        config.sidebarCollapsed = userSidebarCollapsed
        config.sidebarWidth = chromeState.width
        if let pane = chromeState.activePane {
            config.sidebarActivePane = pane.rawValue
        }
        config.browserWidth = chromeState.browserWidth
        // Capture the latest per-pane titles before tearing down the stations,
        // so restored panes show their real titles instead of the branch name.
        terminalCoordinator.saveAllSplitLayouts()
        saveConfig()
        // Debounced Config.save may not flush before process exit — force it.
        config.saveNow()
        BrowserTabStore.shared.flush()
        terminalCoordinator.cleanup()
    }
}

// MARK: - ChromeHeaderDelegate

extension MainWindowController: ChromeHeaderDelegate {
    func chromeDidSelectPane(_ pane: ChromeLeftPane) {
        selectChromePane(pane)
    }

    func chromeDidToggleSidebar() {
        toggleChromeCollapsed()
    }

}

// MARK: - Theme

extension MainWindowController {
    func toggleThemeAppearance() {
        let isDark = window?.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let next: ThemeMode = isDark ? .light : .dark
        config.themeMode = next.rawValue
        tabCoordinator.config.themeMode = next.rawValue
        terminalCoordinator.config.themeMode = next.rawValue
        updateCoordinator.config.themeMode = next.rawValue
        saveConfig()
        applyThemeMode(next)
    }

    func applyThemeMode(_ mode: ThemeMode) {
        ThemeMode.applyAppearance(mode)
        switch mode {
        case .dark:
            window?.appearance = NSAppearance(named: .darkAqua)
        case .light:
            window?.appearance = NSAppearance(named: .aqua)
        case .system:
            window?.appearance = nil
        }
        NSAppearance.current = window?.effectiveAppearance ?? NSApp.effectiveAppearance
        applyWindowBackgroundStyle()
        // libghostty only learns about appearance when the host pushes it; the
        // KVO observer can race window.appearance, so sync explicitly after toggle.
        GhosttyBridge.shared.refreshColorScheme()
    }
}

private extension MainWindowController {
    func cleanMergedWorktrees() {
        let candidates = tabCoordinator.allWorktrees.map(\.info)
        let repoCache = tabCoordinator.worktreeRepoCache
        guard candidates.contains(where: { !$0.isMainWorktree }) else {
            showWorktreeCleanupAlert(title: "No worktrees to clean", message: "There are no linked worktrees in the current project list.")
            return
        }

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let summary = WorktreeDeleter.cleanMergedWorktrees(worktrees: candidates) { info in
                repoCache[info.path]
                    ?? WorktreeDiscovery.findRepoRoot(from: info.path)
            }

            DispatchQueue.main.async {
                for path in summary.deletedPaths {
                    guard let item = self.tabCoordinator.allWorktrees.first(where: { $0.info.path == path }) else { continue }
                    self.terminalCoordinator.stationManager.removeTree(forPath: path)
                    self.tabCoordinator.worktreeDidDelete(item.info)
                }
                self.tabCoordinator.saveSelectedWorktree()
                self.updateTitleBar()
                self.showWorktreeCleanupSummary(summary)
            }
        }
    }

    func showWorktreeCleanupSummary(_ summary: WorktreeCleanupSummary) {
        if summary.deletedPaths.isEmpty {
            let message = summary.skipped.isEmpty
                ? "No linked worktrees were found."
                : summary.skipped.map { URL(fileURLWithPath: $0.path).lastPathComponent + ": " + $0.reason }.joined(separator: "\n")
            showWorktreeCleanupAlert(title: "No merged worktrees cleaned", message: message)
            return
        }

        let deletedNames = summary.deletedPaths
            .map { URL(fileURLWithPath: $0).lastPathComponent }
            .joined(separator: "\n")
        showWorktreeCleanupAlert(
            title: "Cleaned \(summary.deletedPaths.count) merged worktree\(summary.deletedPaths.count == 1 ? "" : "s")",
            message: deletedNames
        )
    }

    func showWorktreeCleanupAlert(title: String, message: String) {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        if let window {
            alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
    }
}

// MARK: - DashboardDelegate

extension MainWindowController: DashboardDelegate {
    func dashboardDidSelectProject(_ project: String, thread: String) {
        tabCoordinator.dashboardDidSelectProject(project, thread: thread)
    }

    func dashboardDidRequestEnterProject(_ project: String) {
        tabCoordinator.dashboardDidRequestEnterProject(project)
    }

    func dashboardDidReorderCards(order: [String]) {
        config.cardOrder = order
        tabCoordinator.config.cardOrder = order
        saveConfig()
    }

    func dashboardDidRequestCloseRepo(_ project: String) {
        tabCoordinator.showCloseProjectModal(project, window: window)
    }

    func dashboardDidSetProjectBaseBranch(repoPath: String, branch: String?) {
        let key = ProjectBaseBranchStore.mainRepoPath(for: repoPath)
        if let branch, !branch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let clean = ProjectBaseBranchStore.stripOrigin(branch)
            config.projectBaseBranches[key] = clean
            tabCoordinator.config.projectBaseBranches[key] = clean
        } else {
            config.projectBaseBranches.removeValue(forKey: key)
            tabCoordinator.config.projectBaseBranches.removeValue(forKey: key)
        }
        saveConfig()
        ProjectBaseBranchStore.shared.invalidateCache()
        for entry in tabCoordinator.allWorktrees where ProjectBaseBranchStore.mainRepoPath(for: entry.info.path) == key {
            WorktreeGitStatsProvider.evictCommitted(worktreePath: entry.info.path)
        }
        dashboardVC?.updatePanes(tabCoordinator.buildWorktreeRowInfos())
    }

    func dashboardDidRequestDeleteWorktree(path: String) {
        tabCoordinator.dashboardDidRequestDeleteWorktree(path: path, window: window)
    }

    /// The row's Return is the command itself, so the sidebar and every chat
    /// surface stay one behavior.
    func dashboardDidRequestReturnWorktree(path: String) {
        let index = fleetIndex()
        guard let wt = index.worktree(path: path) else {
            NSSound.beep()
            return
        }
        pendingReturnPath = wt.path
        dashboardVC?.setWorktreePending(path: wt.path, pending: true)
        submitBridgeCommand("/return \(index.label(for: wt))") { [weak self] outcome in
            if case .failed = outcome { self?.clearPendingReturn() }
        }
    }

    private func clearPendingReturn() {
        guard let path = pendingReturnPath else { return }
        pendingReturnPath = nil
        dashboardVC?.setWorktreePending(path: path, pending: false)
    }

    func dashboardDidChangeSelection(_ dashboard: DashboardViewController) {
        updateTitleBar()
        tabCoordinator.saveSelectedWorktree()
        config.selectedWorktreePath = tabCoordinator.config.selectedWorktreePath
        saveConfig()
        refreshChromeWorktreeContextEnabled()
        // After the selection's terminal is embedded, which is what "on screen" reads.
        DispatchQueue.main.async { [weak self] in self?.tabCoordinator.markVisiblePanesSeen() }
    }

    func dashboardDidRequestBrowseFiles(worktreePath: String) {
        selectChromePane(.files)
    }


}

// MARK: - SplitContainerDelegate

extension MainWindowController: SplitContainerDelegate {
    func splitContainer(_ view: SplitContainerView, didChangeFocus leafId: String) {
        guard let tree = view.tree else { return }
        let worktreePath = tree.worktreePath
        NotificationCenter.default.post(
            name: .repoViewDidChangeFocusedPane,
            object: self,
            userInfo: ["worktreePath": worktreePath, "focusedLeafId": leafId]
        )
        // Spec: pane focus change drives `Repo · pane` in the terminal header.
        // Paint from cached state immediately, then force a poll so a pane whose
        // title changed since the last cycle refreshes on click rather than in ~2s.
        updateChromeTitle()
        if dashboardVC?.wantsPaneTabFocus == true {
            dashboardVC?.refreshCompactPresentationIfNeeded()
        }
    }

    func splitContainer(_ view: SplitContainerView, didRequestSplit axis: SplitAxis) {
        splitFocusedPane(axis: axis)
    }

    func splitContainer(_ view: SplitContainerView, didRequestClosePane leafId: String) {
        // Close the pane that was actually clicked, in its own container —
        // routing through the active container's focused leaf can hit a
        // different worktree's pane or nothing at all.
        terminalCoordinator.closePane(leafId: leafId, in: view)
        dashboardVC?.refreshCompactPresentationIfNeeded()
    }

    func splitContainer(_ view: SplitContainerView, didRequestSleepPane leafId: String) {
        guard let stationId = view.tree?.root.findLeaf(id: leafId)?.stationId else { return }
        _ = terminalCoordinator.sleepPane(targetStationId: stationId)
    }

    func splitContainer(_ view: SplitContainerView, didRequestWakePane leafId: String) {
        guard let stationId = view.tree?.root.findLeaf(id: leafId)?.stationId else { return }
        _ = terminalCoordinator.wakePane(targetStationId: stationId)
    }

    func splitContainer(_ view: SplitContainerView, didRequestPreview url: URL) {
        dashboardVC?.openFile(path: url.path)
    }

    func splitContainerDidChangeLayout(_ view: SplitContainerView) {
        guard let tree = view.tree else { return }
        terminalCoordinator.saveSplitLayout(tree)
        dashboardVC?.refreshCompactPresentationIfNeeded()
    }
}

// MARK: - PanelCoordinatorDelegate

extension MainWindowController: PanelCoordinatorDelegate {
    func panelCoordinator(_ coordinator: PanelCoordinator, navigateToWorktreePath path: String, paneIndex: Int?) {
        tabCoordinator.handleNavigateToWorktree(worktreePath: path, paneIndex: paneIndex)
    }
}

// MARK: - NewBranchDialogDelegate

extension MainWindowController: NewBranchDialogDelegate {
    func newBranchDialog(_ dialog: NewBranchDialog, didCreateWorktree info: WorktreeInfo, inRepo repoPath: String) {
        // No agent here, but the repo's setup still runs in the new pane.
        guard let setup = WorktreeSetupHook.setupCommand(worktreePath: info.path, repoPath: repoPath) else {
            tabCoordinator.handleNewBranch(info: info, repoPath: repoPath)
            return
        }
        let name = SessionManager.persistentSessionName(for: info.path)
        let backend = runtimeBackend
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            // `seahelmd run` blocks while the setup runs; wait only for the session.
            DispatchQueue.global(qos: .userInitiated).async {
                SessionManager.createDetachedSession(name: name, backend: backend, cwd: info.path,
                                                     agentCommandLine: setup)
            }
            _ = SessionManager.waitUntilSessionExists(name: name, backend: backend, timeoutSeconds: 5.0)
            DispatchQueue.main.async { self?.tabCoordinator.handleNewBranch(info: info, repoPath: repoPath) }
        }
    }
}

// MARK: - WorktreeStatusDelegate

extension MainWindowController: WorktreeStatusDelegate {
    func worktreeStatusDidUpdate(_ status: WorktreeStatus) {
        tabCoordinator.handleWorktreeStatusUpdate(status)
    }

}

// MARK: - Island Overlay

extension MainWindowController {
    private func setupIsland() {
        // Live test hosts must not float an overlay over the desktop.
        guard NSClassFromString("XCTestCase") == nil else { return }

        let model = islandController.model
        configuredIslandLanguage = IslandLanguage.readConfig()
        model.onNavigate = { [weak self] worktreePath, paneIndex in
            self?.tabCoordinator.handleNavigateToWorktree(worktreePath: worktreePath, paneIndex: paneIndex)
            self?.window?.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        model.onOptionTapped = { [weak self] order, optionText in
            self?.handleSuggestionTapped(order: order, optionText: optionText)
        }
        model.onRevealCardSource = { [weak self] order in
            self?.revealCardPane(order)
        }
        model.onSubmitCommand = { [weak self] text in
            _ = self?.submitBridgeCommand(text)
        }
        model.commandMenuProvider = { [weak self] trigger, query in
            self?.helmMenuItems(trigger: trigger, query: query) ?? []
        }
        model.onOpenFullPage = { [weak self] in
            self?.openFirstMateChat()
        }
        // First Mate's conversation, Stop, and `/command` routing are shared
        // between the Dynamic Island and the main window's full conversation page.
        model.onSendToFirstMate = { [weak self] text in
            guard let self else { return false }
            if text.hasPrefix("/") {
                // Sent once routed: the core's answer (or its refusal) comes
                // back as the reply, shown under the composer — every command,
                // not only `/new`, which is all `submitBridgeCommand` counts.
                model.commandReply = nil
                self.routeCommand(text) { [weak self, weak model] reply in
                    guard let self else { return }
                    if reply.showsOverview { self.tabCoordinator.switchToTab(0) }
                    if reply.isError { NSSound.beep() }
                    if reply.presentsOnDesktop { self.presentCommandReply(reply) }
                    if !reply.text.isEmpty {
                        model?.commandReply = IslandCommandReply(text: reply.text, isError: reply.isError)
                    }
                }
                return true
            }
            return self.tabCoordinator.firstMate.sendUserMessage(text)
        }
        model.onInterruptFirstMate = { [weak self] in
            self?.tabCoordinator.firstMate.interrupt()
        }
        model.onTurnOnFirstMate = { [weak self] in
            self?.tabCoordinator.firstMate.turnOn()
        }
        if config.islandEnabled {
            islandController.install()
        }
        // Poll First Mate's timeline while either the Island or the main-window
        // conversation page is visible (fallback alongside the live stream).
        islandMateTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            self?.refreshIslandConversation()
        }

        tabCoordinator.cards.addObserver { [weak self] in
            self?.refreshIsland()
        }
        // Told when the gateway goes silent or answers again; its grace
        // running out is caught by the slow refresh below.
        GatewayLink.shared.onReachabilityChange = { [weak self] in
            self?.refreshIsland()
        }
        ScreenShareService.shared.onViewersChange = { [weak self] in
            self?.refreshIsland()
        }
        // Push-driven: worktree status changes arrive via
        // tabCoordinatorRequestUpdateTitleBar. The timer is only a slow
        // fallback for async stragglers (e.g. title resolution finishing
        // later). Notification history no longer feeds the island.
        islandRefreshTimer = Timer.scheduledTimer(withTimeInterval: 10.0, repeats: true) { [weak self] _ in
            self?.refreshIsland()
        }
        refreshIsland()
    }

    /// Jump to the pane that raised `card` without resolving it.
    private func revealCardPane(_ card: Card) {
        let path = card.worktreePath
        tabCoordinator.handleNavigateToWorktree(worktreePath: path, paneIndex: nil)
        let terminalID = card.terminalID
        // Embed/layout of the split container is deferred; focus after it lands.
        if !terminalID.isEmpty {
            DispatchQueue.main.async { [weak self] in
                _ = self?.terminalCoordinator.focusPane(targetStationId: terminalID)
            }
        }
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    /// Surface new suggestions in the First Mate sidebar while Seahelm is frontmost
    /// AND the card belongs to the worktree on screen — dropping a panel over the
    /// notch you are already looking at reads as a glitch, and the sidebar is where
    /// that card lives anyway. A card from any other worktree goes to the island
    /// instead (`openForEvent(targetVisible:)`), which is the only surface that can
    /// show it without navigating the window out from under the user.
    /// Registered independently of the island so it still works with it disabled.
    private func setupSuggestionReveal() {
        guard NSClassFromString("XCTestCase") == nil else { return }
        tabCoordinator.cards.addObserver { [weak self] in
            self?.revealFirstMateForNewSuggestions()
        }
        revealFirstMateForNewSuggestions()
    }

    private func revealFirstMateForNewSuggestions() {
        let suggestions = tabCoordinator.cards.cards.filter { !$0.isFirstMates }
        let fresh = revealedSuggestions.absorb(suggestions)
        // Only while frontmost: in the background the island already pops, and
        // re-opening the sidebar on a suggestion the user never saw arrive would
        // rearrange the window behind their back. And only for a card this
        // sidebar can actually show — a suggestion from another worktree is the
        // island's job, so revealing the current worktree's First Mate tab for
        // it would rearrange the window and still not show the card.
        guard NSApp.isActive else { return }
        guard fresh.contains(where: { tabCoordinator.isWorktreeVisible($0.worktreePath) }) else { return }
        guard chromeState.isCollapsed || chromeState.activePane != .firstMate else { return }
        // Layout only — first responder stays in the terminal so the reveal never
        // eats a keystroke mid-sentence.
        chromeState.setActivePane(.firstMate)
        applyChromeState(animated: true)
    }

    /// The island's left bar is the worktree's label; a pick should not wait
    /// for the 10s fallback timer to show there.
    @objc private func handleWorktreeLabelDidChange(_ note: Notification?) {
        refreshIsland()
    }

    /// First Mate's state shared by the island and the main-window conversation page.
    func refreshIslandFirstMate() {
        guard config.islandEnabled || dashboardVC?.isShowingFirstMateChat == true else { return }
        let model = islandController.model
        let firstMate = tabCoordinator.firstMate
        // The core's reading first: it follows the user when config.json sets
        // no language. Its absence (no core) falls back to the file.
        let language = firstMate.language.map { IslandLanguage.fromCode($0) } ?? configuredIslandLanguage
        if model.language != language { model.language = language }
        let (word, _) = FirstMateStateText.describe(firstMate.state.activity, isChinese: model.language.isChinese)
        let tone = FirstMateStateText.tone(firstMate.state)
        if model.mateActivity != word { model.mateActivity = word }
        if model.mateTone != tone { model.mateTone = tone }
        if model.mateRunning != firstMate.isRunning { model.mateRunning = firstMate.isRunning }
        let busy = firstMate.state.activity == .thinking
        if model.mateBusy != busy { model.mateBusy = busy }
    }

    /// While either the opened island or the main-window conversation page is
    /// visible: First Mate's timeline, read off main.
    fileprivate func refreshIslandConversation() {
        let model = islandController.model
        let chatVisible = dashboardVC?.isShowingFirstMateChat == true
        guard (config.islandEnabled && model.isOpened) || chatVisible, !islandMateFetching else { return }
        islandMateFetching = true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let messages = FirstMateLink.timeline()
            DispatchQueue.main.async {
                guard let self else { return }
                self.islandMateFetching = false
                if model.mateMessages != messages { model.mateMessages = messages }
            }
        }
    }

    fileprivate func refreshIsland() {
        guard config.islandEnabled || dashboardVC?.isShowingFirstMateChat == true else { return }
        let model = islandController.model
        refreshIslandFirstMate()

        // Aggregate per-worktree: the highest-urgency pane wins the row.
        // The island only shows worktrees with activity in the last 24 hours —
        // it is a "what's happening now" surface, not the full fleet list.
        let activityCutoff = Date().addingTimeInterval(-24 * 60 * 60)
        var byWorktree: [String: IslandAgentRow] = [:]
        for pane in Fleet.shared.allPanes() where !FirstMatePane.isFirstMate(worktreePath: pane.worktreePath) {
            let lastActivity = statusAggregator.lastActivity(for: pane.worktreePath) ?? pane.startedAt
            guard let lastActivity, lastActivity >= activityCutoff else { continue }
            // Same resolver as the dashboard cards, but via the shared TTL
            // cache — a direct resolve() reads session JSONL from disk, and
            // this runs on main for every pane on every island refresh.
            // Warm the cache off-main; the next tick picks up the result.
            WorktreeTitleCache.shared.title(
                worktreePath: pane.worktreePath,
                lastUserPrompt: pane.lastUserPrompt,
                branch: pane.branch
            ) { _ in }
            let cachedTitle = WorktreeTitleCache.shared.cachedTitle(worktreePath: pane.worktreePath)
            let row = IslandAgentRow(
                id: pane.worktreePath,
                project: pane.project,
                branch: pane.branch,
                status: pane.status,
                message: pane.lastAssistantMessage.isEmpty ? pane.lastMessage : pane.lastAssistantMessage,
                // The island row already renders the branch separately — drop a
                // title that is just the branch fallback.
                title: (cachedTitle == pane.branch ? "" : cachedTitle) ?? pane.lastUserPrompt,
                label: WorktreeLabelStore.shared.label(forWorktree: pane.worktreePath)
            )
            if let existing = byWorktree[pane.worktreePath] {
                if Self.notificationPriorityScoreForIsland(row.status) > Self.notificationPriorityScoreForIsland(existing.status) {
                    byWorktree[pane.worktreePath] = row
                }
            } else {
                byWorktree[pane.worktreePath] = row
            }
        }
        // Branch alone ties for every "main" worktree, and dictionary order plus
        // Swift's unstable sort made those rows shuffle on each refresh. Break
        // ties deterministically: project, then path (unique).
        let rows = byWorktree.values.sorted {
            ($0.branch, $0.project, $0.id) < ($1.branch, $1.project, $1.id)
        }
        if model.rows != rows { model.rows = rows }

        // Equality-gate every assignment: this runs on a 2s timer, and an
        // ungated @Observable set re-evaluates the SwiftUI island every tick
        // even when nothing changed.
        model.showCards(IslandModel.newestSuggestions(from: tabCoordinator.cards.cards))
        let orders = model.orders
        let index = fleetIndex()
        var sourceLabels: [String: String] = [:]
        for card in orders where card.paneSessionKey != FirstMatePane.sessionName && !card.isFirstMates {
            guard let pane = index.panes.first(where: {
                (!card.paneSessionKey.isEmpty && $0.sessionKey == card.paneSessionKey)
                    || (!card.terminalID.isEmpty && $0.id == card.terminalID)
            }) else {
                let worktreeName = WorktreeRef.name(branch: card.branch, path: card.worktreePath)
                sourceLabels[card.id] = worktreeName.isEmpty ? card.project : worktreeName
                continue
            }
            sourceLabels[card.id] = index.cardSourceLabel(for: pane)
        }
        if model.liveCardSourceLabels != sourceLabels { model.liveCardSourceLabels = sourceLabels }

        // A core that does not answer is invisible everywhere else: every pane
        // just stops changing, indistinguishable from a fleet with nothing to
        // say.
        let warning = IslandWarning.screen(viewers: ScreenShareService.shared.viewers,
                                           isChinese: model.language.isChinese) ?? IslandWarning.current(
            coreUnreachableSince: CoreLink.shared.unreachableSince,
            gatewayUnreachableSince: GatewayLink.shared.unreachableSince,
            controlChannel: tabCoordinator.terminalCoordinator?.controlSocketServer?.state,
            isChinese: model.language.isChinese)
        if model.warning != warning { model.warning = warning }

        // A new suggestion is actionable — expand so the card is visible
        // without hovering. Nothing else opens the island: status changes are
        // Notification Center's job. Frontmost, this yields to the First Mate
        // sidebar only for a card that sidebar is actually showing — a
        // suggestion raised in a worktree that isn't on screen pops here.
        let fresh = islandSeenSuggestions.absorb(orders)
        if config.islandEnabled {
            if IslandModel.shouldOpen(for: fresh), !model.isOpened {
                let targetVisible = (dashboardVC?.isShowingFirstMateChat == true && NSApp.isActive)
                    || fresh.allSatisfy { tabCoordinator.isWorktreeVisible($0.worktreePath) }
                if let target = fresh.first(where: IslandModel.isActionable) {
                    islandController.openForEvent(targetVisible: targetVisible, targetCardID: target.id)
                }
            }
            islandController.updateVisibility()
        }
    }

    private static func notificationPriorityScoreForIsland(_ status: AgentStatus) -> Int {
        switch status {
        case .error, .exited: return 4
        case .waiting: return 3
        case .running: return 2
        case .idle: return 1
        case .unknown: return 0
        }
    }
}

// MARK: - Notification Navigation

extension MainWindowController {
    @objc private func handleNavigateToWorktree(_ notification: Notification) {
        guard let worktreePath = notification.userInfo?["worktreePath"] as? String else { return }
        let paneIndex = notification.userInfo?["paneIndex"] as? Int
        tabCoordinator.handleNavigateToWorktree(worktreePath: worktreePath, paneIndex: paneIndex)
    }

    @objc private func handleNotificationHistoryDidChange(_ notification: Notification?) {
        updatePrimaryCapsuleNotification()
    }

    private func updatePrimaryCapsuleNotification() {
        pruneDismissedPrimaryCapsuleNotificationIDs()
        let entry = Self.selectPrimaryCapsuleNotification(
            from: NotificationHistory.shared.entries,
            excluding: dismissedPrimaryCapsuleNotificationIDs
        )
        let previousID = primaryCapsuleNotification?.id
        primaryCapsuleNotification = entry
        if let entry, entry.id != previousID {
            schedulePrimaryCapsuleAutoDismiss(for: entry)
        } else if entry == nil {
            primaryCapsuleDismissWorkItem?.cancel()
            primaryCapsuleDismissWorkItem = nil
        }
    }

    static func selectPrimaryCapsuleNotification(
        from entries: [NotificationEntry],
        excluding excludedIDs: Set<UUID> = []
    ) -> NotificationEntry? {
        let unreadEntries = entries.filter { !$0.isRead }
        let visibleEntries = unreadEntries.filter { !excludedIDs.contains($0.id) }
        guard !visibleEntries.isEmpty else { return nil }
        return highestPriorityNotification(in: visibleEntries)
    }

    private static func highestPriorityNotification(in entries: [NotificationEntry]) -> NotificationEntry? {
        entries.max { lhs, rhs in
            let left = notificationPriorityScore(for: lhs)
            let right = notificationPriorityScore(for: rhs)
            if left == right {
                return lhs.timestamp < rhs.timestamp
            }
            return left < right
        }
    }

    private static func notificationPriorityScore(for entry: NotificationEntry) -> Int {
        switch entry.status {
        case .error, .exited:
            return 4
        case .waiting:
            return 3
        case .idle:
            return entry.isRead ? 1 : 2
        default:
            return entry.isRead ? 0 : 1
        }
    }

    private func schedulePrimaryCapsuleAutoDismiss(for entry: NotificationEntry) {
        primaryCapsuleDismissWorkItem?.cancel()
        let workItem = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.dismissedPrimaryCapsuleNotificationIDs.insert(entry.id)
            if self.primaryCapsuleNotification?.id == entry.id {
                self.primaryCapsuleNotification = nil
            }
        }
        primaryCapsuleDismissWorkItem = workItem
        DispatchQueue.main.asyncAfter(
            deadline: .now() + Self.primaryCapsuleDisplayDuration,
            execute: workItem
        )
    }

    private func pruneDismissedPrimaryCapsuleNotificationIDs() {
        let validIDs = Set(NotificationHistory.shared.entries.map(\.id))
        dismissedPrimaryCapsuleNotificationIDs.formIntersection(validIDs)
    }
}

// MARK: - SettingsDelegate

extension MainWindowController: SettingsDelegate {
    /// Live panes, so a rule's target is picked from what exists rather than
    /// recalled from memory.
    func settingsPaneTargets(_ settings: SettingsViewController) -> [PaneSnapshot] {
        tabCoordinator.controlDataSource?.snapshotPanes() ?? []
    }

    /// Session names the live panes are attached to, so the monitor can mark a
    /// kill that would take an agent down with it.
    func settingsActiveSessionNames(_ settings: SettingsViewController) -> Set<String> {
        activePaneSessionNamesForCleanup()
    }

    /// Session names that currently exist as pane leaves in the live UI trees.
    /// Orphan cleanup treats this set as authoritative.
    func activePaneSessionNamesForCleanup() -> Set<String> {
        tabCoordinator.livePaneSessionNames()
    }

    func settingsDidUpdateConfig(_ settings: SettingsViewController, config: Config) {
        let oldPaths = Set(self.config.workspacePaths)
        let oldThemeMode = self.config.themeMode
        // Preserve split layouts — SettingsVC doesn't track them
        var merged = config
        merged.splitLayouts = terminalCoordinator.config.splitLayouts
        self.config = merged
        tabCoordinator.config = merged
        terminalCoordinator.config = merged
        tabCoordinator.applyAutopilotConfig()
        updateCoordinator.config = merged
        if oldThemeMode != merged.themeMode {
            applyThemeMode(ThemeMode(rawValue: merged.themeMode) ?? .system)
        }
        configuredIslandLanguage = IslandLanguage.readConfig()
        refreshIsland()
        normalizeBackendAvailabilityIfNeeded()

        let newPaths = Set(config.workspacePaths)
        if oldPaths != newPaths {
            tabCoordinator.loadWorkspaces()
        }
    }
}

// MARK: - Auto-Update

extension MainWindowController {
    @objc func checkForUpdates() {
        updateCoordinator.checkForUpdates()
    }

}

// MARK: - NSMenuItemValidation

extension MainWindowController: NSMenuItemValidation {
    /// Sparkle disables "Check for Updates..." while a check is already in flight.
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        if item.action == #selector(checkForUpdates) {
            return updateCoordinator.validateMenuItem(item)
        }
        if item.action == #selector(toggleZoomFocusedPane) {
            if browserTakesZoomKey {
                item.title = windowChrome?.browserMaximized == true ? "Restore Terminal" : "Fill Window with Browser"
                return true
            }
            item.title = "Zoom Pane"
            return dashboardVC?.wantsPaneTabFocus != true
        }
        if item.action == #selector(toggleBrowser) {
            item.state = windowChrome?.isBrowserShown == true ? .on : .off
        }
        return true
    }
}


// MARK: - TabCoordinatorDelegate

extension MainWindowController: TabCoordinatorDelegate {
    func tabCoordinator(_ coordinator: TabCoordinator, embedViewController vc: NSViewController) {
        embedViewController(vc)
    }
    func tabCoordinatorDidSwitchTab(_ coordinator: TabCoordinator) {
    }
    func tabCoordinatorRequestUpdateTitleBar(_ coordinator: TabCoordinator) {
        updateTitleBar()
        // Fires on every worktree status change — the island's push channel
        // for agent rows (replaces the old 2s full-rebuild poll).
        refreshIsland()
    }
    func tabCoordinatorRequestShowNewBranchDialog(_ coordinator: TabCoordinator) {
        showNewBranchDialog()
    }
    func tabCoordinatorRequestClearContentContainer(_ coordinator: TabCoordinator) {
        // Keep the chrome shell mounted; switchToTab(0) re-slots dashboard hosts.
    }
    func tabCoordinator(_ coordinator: TabCoordinator, worktreesDidVanish paths: [String]) {
        for path in paths {
            tabCoordinator.cards.clear(worktreePath: path)
        }
    }
}

// MARK: - TerminalCoordinatorDelegate

extension MainWindowController: TerminalCoordinatorDelegate {
    func terminalCoordinatorDidUpdateSurfaces(_ coordinator: TerminalCoordinator) {
        statusAggregator.sync(trees: coordinator.stationManager.all)
    }

    func terminalCoordinator(_ coordinator: TerminalCoordinator, didDeleteWorktree info: WorktreeInfo) {
        // Sweep the worktree's cards before the UI drops it: deleting a worktree
        // takes every pane with it, so worktree-scoped cards are stale too.
        tabCoordinator.cards.clear(worktreePath: info.path)
        worktreeDidDelete(info)
    }

    func terminalCoordinator(_ coordinator: TerminalCoordinator, didCloseLastPaneInWorktree path: String) {
        tabCoordinator.worktreeSessionDidEnd(path)
    }
}

// MARK: - Bridge Actions

extension MainWindowController {
    /// A tapped option. The core answers every card itself (keys into the
    /// agent's dialog, First Mate's ask, a card of ours back as
    /// `card.answered`), then sends the cards again.
    func handleSuggestionTapped(order card: Card, optionText: String) {
        tabCoordinator.cards.answer(card, label: optionText)
    }

    /// What the pane shows: the live surface's viewport, or for a pane whose tab
    /// is not open, the tail of its seahelmd session.
    private func paneScreen(terminalID: String) -> String? {
        guard let station = StationRegistry.shared.station(forId: terminalID) else { return nil }
        if station.canDeliverInput, let text = station.readViewportText() { return text }
        guard let key = station.paneSessionKey, !key.isEmpty else { return nil }
        return SeahelmdChannel(paneSessionKey: key).readOutput(lines: 40)
    }

}


// MARK: - Sharing one pane

extension MainWindowController: PaneSharing {
    /// A link another machine opens to see only the focused pane, minted by
    /// seahelm-gateway (`share.create`).
    func shareFocusedPane(lifetime: ShareLinkLifetime,
                          completion: @escaping (Result<PaneShareOffer, GatewayClient.Failure>) -> Void) {
        guard let path = tabCoordinator.selectedPane?.worktreePath,
              let stationId = PaneTitleResolver.focusedStationId(
                in: terminalCoordinator.stationManager.tree(forPath: path)),
              let key = StationRegistry.shared.station(forId: stationId)?.paneSessionKey,
              !key.isEmpty else {
            completion(.failure(.rpc(code: 0, message: "No pane to share.")))
            return
        }
        let pane = tabCoordinator.controlDataSource?.snapshotPanes().first { $0.paneSessionKey == key }
        let title = (pane?.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let label = !title.isEmpty ? title
            : pane.map { "\($0.project) \u{00B7} \($0.branch)" } ?? URL(fileURLWithPath: path).lastPathComponent
        GatewayClient.createShare(paneSessionKey: key, label: label, lifetime: lifetime, recipient: nil) { result in
            switch result {
            case .failure(let failure):
                completion(.failure(failure))
            case .success(let created):
                Self.shareOffer(linkId: created.id, url: created.url, paneSessionKey: key, lifetime: lifetime,
                                expiresAt: created.expiresAt, recipient: nil) { completion(.success($0)) }
            }
        }
    }

    func changeShare(_ offer: PaneShareOffer, lifetime: ShareLinkLifetime, completion: @escaping (PaneShareOffer?) -> Void) {
        GatewayClient.updateShare(id: offer.linkId, lifetime: lifetime) { result in
            guard case .success(let link) = result else { return completion(nil) }
            Self.shareOffer(linkId: link.id, url: offer.url, paneSessionKey: offer.paneSessionKey, lifetime: lifetime,
                            expiresAt: link.expiresAt, recipient: link.recipient, completion: completion)
        }
    }

    func changeShare(_ offer: PaneShareOffer, recipient: String?, completion: @escaping (PaneShareOffer?) -> Void) {
        GatewayClient.updateShare(id: offer.linkId, recipient: .some(recipient)) { result in
            guard case .success(let link) = result else { return completion(nil) }
            Self.shareOffer(linkId: link.id, url: offer.url, paneSessionKey: offer.paneSessionKey,
                            lifetime: offer.lifetime, expiresAt: link.expiresAt, recipient: link.recipient,
                            completion: completion)
        }
    }

    func revokeShare(_ offer: PaneShareOffer) {
        GatewayClient.revokeShare(id: offer.linkId)
    }

    func revokeAllShares(paneSessionKey: String) {
        GatewayClient.revokeShares(paneSessionKey: paneSessionKey)
    }

    /// The offer the popover shows: the link, plus what only the gateway
    /// knows — whether its listener is up, and how many other links the pane
    /// has. Completes on main.
    private static func shareOffer(linkId: String, url: String, paneSessionKey: String, lifetime: ShareLinkLifetime,
                                   expiresAt: Date?, recipient: String?,
                                   completion: @escaping (PaneShareOffer) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let status = GatewayClient.call("gateway.status")
            let links = GatewayClient.call("share.list")
            let listening = (try? status.get()).map { GatewayStatus($0).web.listening } ?? false
            let others = ((try? links.get())?["links"] as? [[String: Any]] ?? [])
                .compactMap(GatewayShareLink.init)
                .filter { $0.paneSessionKey == paneSessionKey && $0.id != linkId }.count
            DispatchQueue.main.async {
                completion(PaneShareOffer(url: url, gatewayListening: listening, linkId: linkId,
                                          paneSessionKey: paneSessionKey, lifetime: lifetime,
                                          expiresAt: expiresAt, recipient: recipient, otherLinks: others))
            }
        }
    }
}

// MARK: - First Mate

extension MainWindowController {
    fileprivate func setupFirstMate(_ dashboard: DashboardViewController) {
        let firstMate = tabCoordinator.firstMate
        firstMate.onStateChange = { [weak self] _ in
            self?.refreshIslandFirstMate()
        }
        firstMate.onConfigured = { [weak self] enabled, agent in
            self?.adoptFirstMateConfig(enabled: enabled, agent: agent)
        }
    }

    /// config.json changed under the app (seahelm-web or the island turned
    /// First Mate on through `autopilot.configure`, or the user edited the
    /// file): take it into the app's copy, so Settings shows it. A save would
    /// keep the file's value anyway (`Config.merged` writes only keys the app
    /// changed). Nothing is written here: the file already says so.
    fileprivate func adoptFirstMateConfig(enabled: Bool, agent: String) {
        guard config.autopilotEnabled != enabled || config.autopilotAgent != agent else { return }
        config.autopilotEnabled = enabled
        config.autopilotAgent = agent
        tabCoordinator.config.autopilotEnabled = enabled
        tabCoordinator.config.autopilotAgent = agent
    }

    /// Open First Mate's full conversation page in the main window (closing the
    /// floating Island popover if it was open).
    func openFirstMateChat() {
        if islandController.isCommandBarOpen {
            islandController.closeCommandBar()
        }
        tabCoordinator.switchToTab(0)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        dashboardVC?.setFirstMateChatVisible(true)
        refreshIsland()
    }

    /// ⌘J and Fleet ▸ First Mate: toggle First Mate's full conversation page
    /// in the main window.
    @objc func toggleFirstMate() {
        if dashboardVC?.isShowingFirstMateChat == true, window?.isKeyWindow == true {
            dashboardVC?.setFirstMateChatVisible(false)
        } else {
            openFirstMateChat()
        }
    }

    func settingsOpenFirstMate(_ settings: SettingsViewController) {
        openFirstMateChat()
    }

    fileprivate func setAutopilot(enabled: Bool, paused: Bool) {
        config.autopilotEnabled = enabled
        config.autopilotPaused = paused
        tabCoordinator.config.autopilotEnabled = enabled
        tabCoordinator.config.autopilotPaused = paused
        saveConfig()
        tabCoordinator.applyAutopilotConfig()
    }
}

// MARK: - Fleet facts and chat helpers

extension MainWindowController {

    func sayToFirstMate(_ text: String) -> Bool {
        tabCoordinator.firstMate.sendUserMessage(text)
    }

    /// The fleet as the Helm menu offers it, each pane with the core's `#n`.
    func fleetIndex() -> FleetIndex {
        let panes = Fleet.shared.allPanes()
            .filter { !FirstMatePane.isFirstMate(worktreePath: $0.worktreePath) }
            .map { pane -> PaneRef in
            let sessionKey = pane.station?.paneSessionKey ?? ""
            return PaneRef(handle: CoreLink.shared.handle(forSession: sessionKey), id: pane.id, sessionKey: sessionKey,
                           project: pane.project, branch: pane.branch, worktreePath: pane.worktreePath,
                           type: pane.agentType.displayName, title: PaneTitleResolver.title(for: pane),
                           // `displayStatus`, the same field the dashboard
                           // draws — a pane whose agent is idle while its
                           // background work runs reads as busy on both. The
                           // raw `status` is for edges and notifications; using
                           // it here made `/status` on a phone disagree with
                           // the fleet on screen, which is the one thing a
                           // remote listing must not do.
                           status: pane.displayStatus,
                           // The assistant's own prose where there is any; a screen
                           // scan makes poor reading in a chat or a mail.
                           lastMessage: pane.lastAssistantMessage.isEmpty ? pane.lastMessage : pane.lastAssistantMessage)
        }
        let worktrees = tabCoordinator.allWorktrees.map {
            WorktreeRef(repo: tabCoordinator.repoName(forWorktree: $0.info.path),
                        branch: $0.info.branch, path: $0.info.path, isMain: $0.info.isMainWorktree)
        }
        let repos = tabCoordinator.config.workspacePaths.map {
            RepoRef(name: URL(fileURLWithPath: $0).lastPathComponent, path: $0)
        }
        return FleetIndex(panes: panes, worktrees: worktrees, repos: repos)
    }

    /// The desktop talks to the selected worktree's pane: its seahelmd
    /// session, which the core keys panes by (else the app's id, its alias).
    var desktopBoundPaneKey: String? {
        guard let path = dashboardVC?.lastCommittedWorktreePath,
              let pane = Fleet.shared.pane(forWorktree: path) else { return nil }
        let session = pane.station?.paneSessionKey ?? ""
        return session.isEmpty ? pane.id : session
    }

    func selectWorktree(path: String) {
        dashboardVC?.commitWorktreeSelection(path: path)
    }
}
