import Foundation
import CoreGraphics

struct Config: Codable {
    var workspacePaths: [String]
    var activeWorkspaceIndex: Int
    var terminalRowCacheSize: Int
    var agentDetect: AgentDetectConfig
    var webhook: WebhookConfig
    var autoUpdate: UpdateConfig
    var cardOrder: [String]
    var themeMode: String
    /// Palette for the terminal surfaces — see `TerminalThemeMode`. `"app"`
    /// (default) follows the app appearance live; `"dark"`/`"light"` pin it.
    var terminalThemeMode: String
    var worktreeStartedAt: [String: String]
    /// Per-worktree last real-activity timestamp (ISO8601). Persisted so the
    /// >8h idle-collapse survives app restarts instead of resetting to launch.
    var worktreeLastActivityAt: [String: String]
    var splitLayouts: [String: CodableSplitNode]
    var activeTabRepoPath: String?
    var selectedWorktreePath: String?
    var activeWorktreePaths: [String: String]
    var focusedPaneIds: [String: String]
    /// Per-session agent resume refs, keyed by backend session name. Populated
    /// from agent hook events; used to relaunch the agent (e.g. `claude
    /// --resume <id>`) when a backend session is recreated instead of falling
    /// back to a plain shell.
    /// Vibe-island style notch overlay showing notifications + suggestions.
    var islandEnabled: Bool
    /// First Mate: off until the user turns it on.
    var autopilotEnabled: Bool
    /// Turned on but holding: events are recorded, nothing is handed over.
    var autopilotPaused: Bool
    /// The user's default level per First Mate action (`AutopilotAction` raw
    /// value → `AutonomyLevel` raw value). Rules in a repo's yml override it.
    var autopilotAutonomy: [String: String]
    /// Which agent First Mate runs as (`AgentType` raw value; see `FirstMatePane.agents`).
    var autopilotAgent: String
    var sidebarWidth: CGFloat
    /// Whether the chrome left column is collapsed. Survives relaunch with
    /// `sidebarActivePane` so First Mate / files / changes layout is restored.
    var sidebarCollapsed: Bool
    /// Last chrome left pane (`ChromeLeftPane.rawValue`). Default First Mate.
    var sidebarActivePane: String
    /// The Browser column's preferred width.
    var browserWidth: CGFloat
    /// First-launch marker. New installs start `false`; the first launch picks
    /// `defaultAgent` from PATH and sets it. (It once gated a setup wizard, which
    /// is gone; legacy configs that omit the key decode as `true`.)
    var onboardingCompleted: Bool
    /// Primary AI agent new worktrees start (`AgentType.rawValue`).
    var defaultAgent: String
    /// When true, agent launch commands append skip-permission / yolo flags.
    var agentYolo: Bool
    /// When true, a Claude pane whose agent starts working in a freshly created
    /// worktree of its repo is forked there automatically (`PaneFork.shouldAutoFork`).
    var autoForkPanes: Bool
    /// Agent manifest ids whose hooks to install at launch; empty installs all.
    var enabledHookAgents: [String]
    /// Desktop notification sound: `default`, `defaultCritical`, or `none`.
    var notificationSound: String
    /// Ask before quitting. Cleared by the alert's "Don't ask again" checkbox.
    var confirmBeforeQuit: Bool
    /// Per-project default base branch overrides, keyed by repo root path
    /// (e.g. `"/path/to/teamclu": "dev"`). Omitted repos use `origin/HEAD`
    /// falling back to `main` / `master`.
    var projectBaseBranches: [String: String]
    /// Protect the machine from runaway Claude/Codex process trees.
    var agentMemoryGuard: AgentMemoryGuardConfig
    /// Reclaim the render cost of panes that have been off screen a while.
    var autoSleep: AutoSleepConfig

    enum CodingKeys: String, CodingKey, CaseIterable {
        case workspacePaths = "workspace_paths"
        case activeWorkspaceIndex = "active_workspace_index"
        case terminalRowCacheSize = "terminal_row_cache_size"
        case agentDetect = "agent_detect"
        case webhook
        case autoUpdate = "auto_update"
        case cardOrder = "card_order"
        case themeMode = "theme_mode"
        case terminalThemeMode = "terminal_theme_mode"
        case worktreeStartedAt = "worktree_started_at"
        case worktreeLastActivityAt = "worktree_last_activity_at"
        case splitLayouts = "split_layouts"
        case activeTabRepoPath = "active_tab_repo_path"
        case selectedWorktreePath = "selected_worktree_path"
        case activeWorktreePaths = "active_worktree_paths"
        case focusedPaneIds = "focused_pane_ids"
        case islandEnabled = "island_enabled"
        case autopilotEnabled = "autopilot_enabled"
        case autopilotPaused = "autopilot_paused"
        case autopilotAutonomy = "autopilot_autonomy"
        case autopilotAgent = "autopilot_agent"
        case sidebarWidth = "sidebar_width"
        case sidebarCollapsed = "sidebar_collapsed"
        case sidebarActivePane = "sidebar_active_pane"
        case browserWidth = "browser_width"
        case onboardingCompleted = "onboarding_completed"
        case defaultAgent = "default_agent"
        case agentYolo = "agent_yolo"
        case autoForkPanes = "auto_fork_panes"
        case enabledHookAgents = "enabled_hook_agents"
        case notificationSound = "notification_sound"
        case confirmBeforeQuit = "confirm_before_quit"
        case projectBaseBranches = "project_base_branches"
        case agentMemoryGuard = "agent_memory_guard"
        case autoSleep = "auto_sleep"
    }

    init() {
        workspacePaths = []
        activeWorkspaceIndex = 0
        terminalRowCacheSize = 200
        agentDetect = AgentDetectConfig.default
        webhook = WebhookConfig()
        autoUpdate = UpdateConfig()
        cardOrder = []
        themeMode = "system"
        terminalThemeMode = TerminalThemeMode.app.rawValue
        worktreeStartedAt = [:]
        worktreeLastActivityAt = [:]
        splitLayouts = [:]
        activeTabRepoPath = nil
        selectedWorktreePath = nil
        activeWorktreePaths = [:]
        focusedPaneIds = [:]
        islandEnabled = true
        autopilotEnabled = false
        autopilotPaused = false
        autopilotAutonomy = [:]
        autopilotAgent = AgentType.claudeCode.rawValue
        sidebarWidth = 300
        sidebarCollapsed = false
        sidebarActivePane = ChromeLeftPane.firstMate.rawValue
        browserWidth = ChromeLayoutMetrics.defaultBrowserWidth
        onboardingCompleted = false
        defaultAgent = AgentType.claudeCode.rawValue
        agentYolo = false
        autoForkPanes = true
        enabledHookAgents = []
        notificationSound = "default"
        confirmBeforeQuit = true
        projectBaseBranches = [:]
        agentMemoryGuard = .default
        autoSleep = .default
    }

    /// Every key is read on its own: a value of the wrong type (a hand edit,
    /// an older or newer app) falls back to that key's default and is logged,
    /// and the rest of the file still loads. Before, one bad key failed the
    /// whole decode, the app ran on defaults, and its next save wrote those
    /// defaults over the workspace list and every layout.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        workspacePaths = container.lenient([String].self, forKey: .workspacePaths) ?? []
        activeWorkspaceIndex = container.lenient(Int.self, forKey: .activeWorkspaceIndex) ?? 0
        terminalRowCacheSize = container.lenient(Int.self, forKey: .terminalRowCacheSize) ?? 200
        agentDetect = (container.lenient(AgentDetectConfig.self, forKey: .agentDetect) ?? .default)
            .includingMissingDefaultPanes()
        webhook = container.lenient(WebhookConfig.self, forKey: .webhook) ?? WebhookConfig()
        autoUpdate = container.lenient(UpdateConfig.self, forKey: .autoUpdate) ?? UpdateConfig()
        cardOrder = container.lenient([String].self, forKey: .cardOrder) ?? []
        themeMode = container.lenient(String.self, forKey: .themeMode) ?? "system"
        terminalThemeMode = container.lenient(String.self, forKey: .terminalThemeMode)
            ?? TerminalThemeMode.app.rawValue
        worktreeStartedAt = container.lenient([String: String].self, forKey: .worktreeStartedAt) ?? [:]
        worktreeLastActivityAt = container.lenient([String: String].self, forKey: .worktreeLastActivityAt) ?? [:]
        // One unreadable layout costs that worktree its splits, not every worktree.
        splitLayouts = (container.lenient([String: Lossy<CodableSplitNode>].self, forKey: .splitLayouts) ?? [:])
            .compactMapValues(\.value)
        activeTabRepoPath = container.lenient(String.self, forKey: .activeTabRepoPath)
        selectedWorktreePath = container.lenient(String.self, forKey: .selectedWorktreePath)
        activeWorktreePaths = container.lenient([String: String].self, forKey: .activeWorktreePaths) ?? [:]
        focusedPaneIds = container.lenient([String: String].self, forKey: .focusedPaneIds) ?? [:]
        islandEnabled = container.lenient(Bool.self, forKey: .islandEnabled) ?? true
        autopilotEnabled = container.lenient(Bool.self, forKey: .autopilotEnabled) ?? false
        autopilotPaused = container.lenient(Bool.self, forKey: .autopilotPaused) ?? false
        autopilotAutonomy = container.lenient([String: String].self, forKey: .autopilotAutonomy) ?? [:]
        autopilotAgent = container.lenient(String.self, forKey: .autopilotAgent) ?? AgentType.claudeCode.rawValue
        sidebarWidth = container.lenient(CGFloat.self, forKey: .sidebarWidth) ?? 300
        sidebarCollapsed = container.lenient(Bool.self, forKey: .sidebarCollapsed) ?? false
        let pane = container.lenient(String.self, forKey: .sidebarActivePane)
        sidebarActivePane = ChromeLeftPane(rawValue: pane ?? "")?.rawValue
            ?? ChromeLeftPane.firstMate.rawValue
        browserWidth = container.lenient(CGFloat.self, forKey: .browserWidth)
            ?? ChromeLayoutMetrics.defaultBrowserWidth
        // Missing key = legacy install → already launched. Explicit false = fresh.
        if container.contains(.onboardingCompleted) {
            onboardingCompleted = container.lenient(Bool.self, forKey: .onboardingCompleted) ?? true
        } else {
            onboardingCompleted = true
        }
        defaultAgent = container.lenient(String.self, forKey: .defaultAgent)
            ?? AgentType.claudeCode.rawValue
        agentYolo = container.lenient(Bool.self, forKey: .agentYolo) ?? false
        autoForkPanes = container.lenient(Bool.self, forKey: .autoForkPanes) ?? true
        enabledHookAgents = container.lenient([String].self, forKey: .enabledHookAgents) ?? []
        notificationSound = container.lenient(String.self, forKey: .notificationSound) ?? "default"
        confirmBeforeQuit = container.lenient(Bool.self, forKey: .confirmBeforeQuit) ?? true
        projectBaseBranches = container.lenient([String: String].self, forKey: .projectBaseBranches) ?? [:]
        agentMemoryGuard = container.lenient(AgentMemoryGuardConfig.self, forKey: .agentMemoryGuard) ?? .default
        autoSleep = container.lenient(AutoSleepConfig.self, forKey: .autoSleep) ?? .default
    }

    static let configDir = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent(".config/seahelm")
    static let configPath = configDir.appendingPathComponent("config.json")

    /// Copies the newest pre-existing config dir (~/.config/seamux, else
    /// ~/.config/amux) into ~/.config/seahelm on first launch. Source dirs are
    /// kept for rollback. No-op once ~/.config/seahelm exists.
    static func migrateLegacyConfigDirIfNeeded(
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        fileManager fm: FileManager = .default
    ) {
        let new = home.appendingPathComponent(".config/seahelm")
        guard !fm.fileExists(atPath: new.path) else { return }
        let candidates = [".config/seamux", ".config/amux"]
        for rel in candidates {
            let legacy = home.appendingPathComponent(rel)
            if fm.fileExists(atPath: legacy.path) {
                try? fm.copyItem(at: legacy, to: new)
                return
            }
        }
    }

    static func load() -> Config {
        // Pretend a fresh install: no repos to restore means no stations, and so
        // no `seahelmd attach` into sessions the live app is already driving.
        if DebugFlags.forceEmptyState {
            var empty = Config()
            empty.onboardingCompleted = true
            return empty
        }

        migrateLegacyConfigDirIfNeeded()
        // Support UI test config override via launch argument
        if let idx = CommandLine.arguments.firstIndex(of: "-UITestConfig"),
           idx + 1 < CommandLine.arguments.count {
            let testPath = CommandLine.arguments[idx + 1]
            if let data = FileManager.default.contents(atPath: testPath) {
                return (try? JSONDecoder().decode(Config.self, from: data)) ?? Config()
            }
        }

        guard FileManager.default.fileExists(atPath: configPath.path) else {
            return Config()
        }
        do {
            let data = try Data(contentsOf: configPath)
            var config = try JSONDecoder().decode(Config.self, from: data)
            setBaseline(data)
            if config.migrateCollidingPaneSessions() { config.save() }
            return config
        } catch {
            NSLog("Failed to load config: \(error)")
            // Only a file that is not a JSON object gets here (every key is
            // read on its own). Keep it, and keep this run from writing over
            // it: the defaults below hold no workspaces and no layouts, and
            // saving them would make the loss permanent.
            keepUnreadableCopy()
            writesBlocked = true
            // A corrupt/undecodable config is NOT a fresh install — falling back
            // to defaults here would re-run first-launch setup over it.
            var fallback = Config()
            fallback.onboardingCompleted = true
            return fallback
        }
    }

    /// `config.unreadable-<time>.json` beside the file, so a hand edit gone
    /// wrong can be repaired instead of retyped.
    private static func keepUnreadableCopy() {
        let stamp = ISO8601DateFormatter().string(from: Date()).replacingOccurrences(of: ":", with: "-")
        let copy = configDir.appendingPathComponent("config.unreadable-\(stamp).json")
        do {
            try FileManager.default.copyItem(at: configPath, to: copy)
            NSLog("Config: kept the unreadable file as \(copy.path); not writing config.json this run")
        } catch {
            NSLog("Config: could not keep a copy of the unreadable file: \(error)")
        }
    }

    /// Older split panes used `<base>-N`. That can equal another worktree's
    /// base name when its directory ends in `-N`, making both cards attach the
    /// same seahelmd session. Keep the true base owner on its existing session and
    /// move only the colliding extra pane to the collision-proof `--pane-N`
    /// namespace. Non-colliding legacy panes are deliberately left untouched.
    @discardableResult
    mutating func migrateCollidingPaneSessions() -> Bool {
        var pathsByKey: [String: Set<String>] = [:]
        for (path, layout) in splitLayouts {
            for key in layout.paneSessionKeys where !key.isEmpty {
                pathsByKey[key, default: []].insert(path)
            }
        }
        var claimed = Set(pathsByKey.keys)
        var changed = false
        for (key, paths) in pathsByKey where paths.count > 1 {
            guard let owner = paths.first(where: { SessionManager.persistentSessionName(for: $0) == key }) else {
                continue
            }
            for path in paths where path != owner {
                let base = SessionManager.persistentSessionName(for: path)
                var index = 1
                var replacement = SessionManager.indexedSessionName(base: base, index: index)
                while claimed.contains(replacement) {
                    index += 1
                    replacement = SessionManager.indexedSessionName(base: base, index: index)
                }
                splitLayouts[path] = splitLayouts[path]?.replacingPaneSessionKeys([key: replacement])
                claimed.insert(replacement)
                changed = true
            }
        }
        return changed
    }

    private static let saveQueue = DispatchQueue(label: "com.seahelm.config-save", qos: .utility)
    private static let pendingSaveLock = NSLock()
    private static var pendingSaveWorkItem: DispatchWorkItem?
    /// Identity of the currently scheduled debounced write.
    private static var pendingSaveGeneration = UUID()

    /// The file could not be read at launch: nothing is written this run.
    private static var writesBlocked = false
    /// The app's view of the file as of its last load or write — what it read,
    /// then what it encoded — so a save can tell a key the app changed from a
    /// key someone else changed on disk meanwhile (`merged`).
    private static var baseline: Data?
    private static let baselineLock = NSLock()

    private static func setBaseline(_ data: Data?) {
        baselineLock.lock(); baseline = data; baselineLock.unlock()
    }

    /// Synchronous write. Use when a later `Config.load()` on this same turn of
    /// the run loop must observe the change — the debounced `save()` would still
    /// be pending and the reader would get the stale file.
    func saveNow() {
        guard !DebugFlags.forceEmptyState else { return }
        Config.pendingSaveLock.lock()
        Config.pendingSaveWorkItem?.cancel()
        Config.pendingSaveWorkItem = nil
        Config.pendingSaveGeneration = UUID()
        Config.pendingSaveLock.unlock()
        Config.write(self)
    }

    /// Unit tests run inside the app and build throwaway configs; a save from
    /// one must never reach the user's real file.
    private static let isUnitTest = ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil

    private static func write(_ config: Config) {
        guard !writesBlocked, !isUnitTest else { return }
        do {
            try FileManager.default.createDirectory(at: configDir, withIntermediateDirectories: true)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            keepPreGatewayCopy()
            let encoded = try encoder.encode(config)
            baselineLock.lock()
            let base = baseline
            baselineLock.unlock()
            let data = merged(encoded, existing: try? Data(contentsOf: configPath), base: base)
            try data.write(to: configPath, options: .atomic)
            setBaseline(encoded)
        } catch {
            NSLog("Failed to save config: \(error)")
        }
    }

    /// The keys seahelm-gateway imported; dropped from the file on purpose.
    static let droppedForeignKeys: Set<String> = ["mqtt", "host_gateway", "telegram"]
    private static let ownKeys = Set(CodingKeys.allCases.map(\.rawValue))

    /// What a save writes. Other programs write the same file — seahelm-core
    /// (`autopilot.configure`, `first_mate_language`, …), the GPUI client,
    /// seahelm-web through the core, and the user by hand — so:
    /// - a key this app does not model is kept as the file has it;
    /// - a key it does model is written from `encoded` only if the app changed
    ///   it since `base` (its last load or write). One the app left alone keeps
    ///   whatever the file says now: before, any save (a layout change will do)
    ///   put the app's stale copy back, so turning First Mate on by editing
    ///   config.json was undone before the core read it.
    /// Without a base (no file at launch) the app's keys win, as before.
    static func merged(_ encoded: Data, existing: Data?, base: Data?) -> Data {
        func object(_ data: Data?) -> [String: Any]? {
            data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        }
        func same(_ a: Any?, _ b: Any?) -> Bool {
            switch (a, b) {
            case (nil, nil): return true
            case let (a?, b?): return (a as AnyObject).isEqual(b)
            default: return false
            }
        }
        guard let mine = object(encoded), let theirs = object(existing) else { return encoded }
        let baseObject = object(base)
        var out: [String: Any] = [:]
        for key in Set(mine.keys).union(theirs.keys) where !droppedForeignKeys.contains(key) {
            let value: Any?
            if !ownKeys.contains(key) {
                value = theirs[key]
            } else if let baseObject, same(mine[key], baseObject[key]) {
                value = theirs[key]
            } else {
                value = mine[key] ?? (baseObject == nil ? theirs[key] : nil)
            }
            if let value { out[key] = value }
        }
        let options: JSONSerialization.WritingOptions = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        guard let data = try? JSONSerialization.data(withJSONObject: out, options: options) else { return encoded }
        return same(out as NSDictionary, mine as NSDictionary) ? encoded : data
    }

    /// The keys seahelm-gateway imports on its first start (`mqtt`,
    /// `host_gateway`, `telegram`) are no longer written here, so the first
    /// save would drop them. Until the gateway has imported, the file as it
    /// was is kept beside it as `config.pre-gateway.json`, which the import
    /// reads first. Never overwritten once made.
    static func keepPreGatewayCopy() {
        let fm = FileManager.default
        let copy = configDir.appendingPathComponent("config.pre-gateway.json")
        guard !fm.fileExists(atPath: configDir.appendingPathComponent("gateway/config.json").path),
              !fm.fileExists(atPath: copy.path),
              let data = try? Data(contentsOf: configPath),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              ["mqtt", "host_gateway", "telegram"].contains(where: { obj[$0] != nil }) else { return }
        try? data.write(to: copy, options: .atomic)
        try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: copy.path)
    }

    func save() {
        // A forced-empty-state instance shares the real config path with the
        // live app; saving would persist its pretend-empty view over the real one.
        guard !DebugFlags.forceEmptyState else { return }

        // Debounced async save: coalesces rapid saves into a single write.
        // The pending-item swap is lock-protected — save() has many call sites
        // and an unsynchronized cancel/reassign race can drop a save.
        let configCopy = self
        let generation = UUID()
        let workItem = DispatchWorkItem {
            Config.write(configCopy)
            Config.pendingSaveLock.lock()
            if Config.pendingSaveGeneration == generation {
                Config.pendingSaveWorkItem = nil
            }
            Config.pendingSaveLock.unlock()
        }
        Config.pendingSaveLock.lock()
        Config.pendingSaveWorkItem?.cancel()
        Config.pendingSaveWorkItem = workItem
        Config.pendingSaveGeneration = generation
        Config.pendingSaveLock.unlock()
        Config.saveQueue.asyncAfter(deadline: .now() + 0.3, execute: workItem)
    }
}

/// Decodes to nil instead of throwing, so one bad entry of a collection does
/// not take the others with it.
struct Lossy<T: Decodable>: Decodable {
    let value: T?
    init(from decoder: Decoder) throws { value = try? T(from: decoder) }
}

extension KeyedDecodingContainer {
    /// `decodeIfPresent` that logs a value of the wrong shape and reads it as absent.
    func lenient<T: Decodable>(_ type: T.Type, forKey key: Key) -> T? {
        do {
            return try decodeIfPresent(type, forKey: key)
        } catch {
            NSLog("Config: ignoring \(key.stringValue), not a \(type): \(error)")
            return nil
        }
    }
}

struct AgentMemoryGuardConfig: Codable, Equatable {
    /// Thresholds are stored in MB so the JSON stays readable and stable.
    var warnMB: Int
    var stopMB: Int
    var killMB: Int

    static let `default` = AgentMemoryGuardConfig(
        warnMB: 5 * 1024,
        stopMB: 6 * 1024,
        killMB: 8 * 1024
    )

    enum CodingKeys: String, CodingKey {
        case warnMB = "warn_mb"
        case stopMB = "stop_mb"
        case killMB = "kill_mb"
    }

    var warnBytes: UInt64 { UInt64(max(0, warnMB)) * 1_048_576 }
    var stopBytes: UInt64 { UInt64(max(0, stopMB)) * 1_048_576 }
    var killBytes: UInt64 { UInt64(max(0, killMB)) * 1_048_576 }
}

/// Policy for reclaiming the render cost of panes nobody is looking at. Only
/// the ghostty surface goes away (Metal drawables, screen buffer, the four
/// per-surface threads) — the seahelmd session and the agent inside it keep running,
/// and the pane comes back through the placeholder's Wake button.
struct AutoSleepConfig: Codable, Equatable {
    var enabled: Bool
    /// How long a pane must stay off screen before it is eligible.
    var afterSeconds: Double

    /// Off by default: sleeping is visible (the pane becomes a placeholder), so
    /// it should be something the user turns on, not something that surprises
    /// them the first time they scroll back to an old worktree.
    static let `default` = AutoSleepConfig(enabled: false, afterSeconds: 15 * 60)

    enum CodingKeys: String, CodingKey {
        case enabled
        case afterSeconds = "after_seconds"
    }

    /// Guards against a config that would sleep panes the moment they lose
    /// focus, which reads as panes randomly dying.
    var effectiveAfterSeconds: Double { max(60, afterSeconds) }
}

struct AgentDetectConfig: Codable {
    var agents: [AgentDef]

    static let `default` = AgentDetectConfig(agents: [
        AgentDef(name: "claude", rules: [
            AgentRule(status: "Running", patterns: ["to interrupt", "(thinking)", "moving to task"]),
            AgentRule(status: "Error", patterns: ["ERROR", "error:"]),
            AgentRule(status: "Waiting", patterns: ["?", "(y/n)", "(yes/no)"]),
        ], defaultStatus: "Idle", messageSkipPatterns: ["shift+tab", "accept edits", "to interrupt"]),
        AgentDef(name: "codex", rules: [
            AgentRule(status: "Waiting", patterns: [
                "would you like to run the following command?",
                "would you like to proceed?",
                "yes, proceed",
                "don't ask again",
                "tell codex what to do differently",
            ]),
            AgentRule(status: "Running", patterns: ["to interrupt", "(thinking)", "moving to task"]),
            AgentRule(status: "Error", patterns: ["error:"]),
        ], defaultStatus: "Idle", messageSkipPatterns: ["tip", "shortcuts", "switch layout"]),
        AgentDef(name: "agent", rules: [
            AgentRule(status: "Running", patterns: [
                "ctrl+c to stop", "to interrupt", "esc to abort",
            ]),
            AgentRule(status: "Error", patterns: ["error"]),
            AgentRule(status: "Waiting", patterns: ["?", "> "]),
        ], defaultStatus: "Idle", messageSkipPatterns: [
            "shift+tab", "accept edits", "to interrupt", "ctrl+c to stop",
        ]),
    ])

    func includingMissingDefaultPanes() -> AgentDetectConfig {
        var merged = self
        for defaultPane in Self.default.agents {
            if let index = merged.agents.firstIndex(where: { $0.name == defaultPane.name }) {
                merged.agents[index].mergeMissingDefaults(from: defaultPane)
            } else {
                merged.agents.append(defaultPane)
            }
        }
        return merged
    }
}

struct AgentDef: Codable {
    var name: String
    var rules: [AgentRule]
    var defaultStatus: String
    var messageSkipPatterns: [String]

    enum CodingKeys: String, CodingKey {
        case name, rules
        case defaultStatus = "default_status"
        case messageSkipPatterns = "message_skip_patterns"
    }
}

struct AgentRule: Codable, Equatable {
    var status: String
    var patterns: [String]
}

private extension AgentDef {
    mutating func mergeMissingDefaults(from defaultPane: AgentDef) {
        for defaultRule in defaultPane.rules {
            if let index = rules.firstIndex(where: { $0.status.lowercased() == defaultRule.status.lowercased() }) {
                rules[index].appendMissingPatterns(defaultRule.patterns)
            } else {
                rules.append(defaultRule)
            }
        }
        messageSkipPatterns.appendMissingCaseInsensitive(defaultPane.messageSkipPatterns)
    }
}

private extension AgentRule {
    mutating func appendMissingPatterns(_ defaults: [String]) {
        patterns.appendMissingCaseInsensitive(defaults)
    }
}

private extension Array where Element == String {
    mutating func appendMissingCaseInsensitive(_ defaults: [String]) {
        var existing = Set(map { $0.lowercased() })
        for value in defaults where !existing.contains(value.lowercased()) {
            append(value)
            existing.insert(value.lowercased())
        }
    }
}

/// Hook/event integration settings. The control socket receives passive agent
/// events; Stop hooks are never used to block an agent turn. Legacy port and
/// suggest_on_stop keys in old configs are ignored.
struct WebhookConfig: Codable {
    var enabled: Bool = true

    enum CodingKeys: String, CodingKey {
        case enabled
    }

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
    }
}

struct UpdateConfig: Codable {
    var enabled: Bool = true
    var checkIntervalHours: Int = 1
    var skippedVersion: String? = nil

    enum CodingKeys: String, CodingKey {
        case enabled
        case checkIntervalHours = "check_interval_hours"
        case skippedVersion = "skipped_version"
    }

    init() {}

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        enabled = try container.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        checkIntervalHours = try container.decodeIfPresent(Int.self, forKey: .checkIntervalHours) ?? 1
        skippedVersion = try container.decodeIfPresent(String.self, forKey: .skippedVersion)
    }
}
