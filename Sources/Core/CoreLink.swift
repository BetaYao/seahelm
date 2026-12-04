import Foundation

/// The app's connection to seahelm-core, the service every seahelm client
/// shares (docs/target-architecture.html). The app makes sure the core runs,
/// shows it the fleet, and takes from it what the core owns: the command
/// language (`command.run`), pane handles, and sessions it starts.
///
/// - **Running**: `seahelm-core ensure` at launch, the binary shipped in
///   Contents/Resources/bin beside seahelmd, and again whenever the core has
///   stopped answering for a while (at most every `ensureInterval`): `ensure`
///   starts one only if nothing answers, so it never replaces a live core.
///   While it is silent the island says so (`IslandWarning.core`).
/// - **The fleet**: every 2 s, the panes as `pane.list` answers them
///   (`pane.sync`) and every worktree (`worktrees.set`), so the core watches
///   exactly what the app shows; and every split tree (`layouts.set`), which
///   the core only keeps, so the web (through seahelm-gateway) can lay a
///   worktree's panes out as the window does (`layout.get`).
/// - **Handles**: the core numbers every pane (`#n`, in `pane.list`) and the
///   app shows its numbers (`handles`), so a chat and the desktop name a
///   pane the same way. A pane the core has not listed yet has none.
/// - **Sessions the core started** (`/new` from a chat): a worktree the app
///   opens for the first time takes the core's session for its first pane
///   instead of starting an empty one beside it.
final class CoreLink {
    static let shared = CoreLink()

    /// What `pane.list` would answer, and every worktree path. Set by the owner.
    var panes: () -> [[String: Any]] = { [] }
    var worktrees: () -> [String] = { [] }
    /// Every live split tree by worktree path (`TerminalCoordinator.liveLayouts`).
    var layouts: () -> [String: [String: Any]] = { [:] }

    /// Whether the core answered the last sync. Main thread.
    private(set) var reachable = false
    /// Since when the core has not answered (from `start` until the first
    /// sync it answers); nil while it does. Main thread.
    private(set) var unreachableSince: Date?
    /// The core's `#n` for each pane, by seahelmd session name, from its last
    /// `pane.list`. Main thread.
    private(set) var handles: [String: Int] = [:]
    private var lastEnsure: Date?
    /// An `ensure` is running (main thread).
    private var ensuring = false
    /// The last `ensure` failed: it is run again, even while a core answers,
    /// since a failed one can leave another build (or a wedged core) running.
    private var ensureFailed = false
    static let ensureInterval: TimeInterval = 15
    /// Worktree path → a live session the core has there that no app pane
    /// uses. Main thread.
    private var adoptable: [String: String] = [:]
    private var timer: Timer?
    private var syncing = false
    /// Set by `stop`: no sync is sent after it, nor one already gathering.
    private var stopped = false

    /// Contents/Resources/bin/seahelm-core, else `$SEAHELM_CORE_BIN`.
    static var binary: String? {
        if let url = Bundle.main.url(forResource: "seahelm-core", withExtension: nil, subdirectory: "bin"),
           FileManager.default.isExecutableFile(atPath: url.path) { return url.path }
        if let env = ProcessInfo.processInfo.environment["SEAHELM_CORE_BIN"], !env.isEmpty { return env }
        return ProcessRunner.commandPath("seahelm-core")
    }

    func start() {
        guard timer == nil else { return }
        unreachableSince = Date()
        ensure()
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.sync() }
    }

    /// Stop showing the core the fleet, before the window tears its panes
    /// down. Teardown empties `StationRegistry` while `Fleet` still lists the
    /// panes, so a sync after it sends every pane without its session and the
    /// core drops them all; the core goes on watching the sessions, which
    /// outlive the app.
    func stop() {
        timer?.invalidate()
        timer = nil
        stopped = true
    }

    /// Start the core if nothing answers on its socket, or replace one from
    /// another build or one that answers nothing (`seahelm-core ensure`).
    private func ensure() {
        guard !ensuring else { return }
        ensuring = true
        lastEnsure = Date()
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let succeeded: Bool
            if let binary = Self.binary {
                succeeded = Self.runEnsure(binary, log: "[CoreLink] seahelm-core")
            } else {
                NSLog("[CoreLink] no seahelm-core binary")
                succeeded = false
            }
            DispatchQueue.main.async {
                self?.ensuring = false
                self?.ensureFailed = !succeeded
            }
        }
    }

    /// The longest an `ensure` may take: asking the running service twice
    /// (3 s each), ending it (up to 7 s), and starting the new one (5 s).
    static let ensureTimeout: TimeInterval = 30

    /// `<binary> ensure`, blocking; whether it succeeded, the reason logged
    /// when not. `GatewayLink` runs its service's the same way.
    static func runEnsure(_ binary: String, log: String) -> Bool {
        let result = ProcessRunner.capture(
            executable: URL(fileURLWithPath: binary), arguments: ["ensure"], timeout: ensureTimeout)
        if !result.succeeded {
            NSLog("%@ ensure failed (exit %@%@): %@", log,
                  result.exitCode.map(String.init) ?? "none",
                  result.timedOut ? ", timed out" : "",
                  result.stderr.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return result.succeeded
    }

    /// Whether an `ensure` is due now: the service silent for a few syncs and
    /// not tried within `interval`; or the last one failed, `interval` ago —
    /// then whether or not the service answers, since a failed `ensure` can
    /// leave the old build running, answering, with nothing to ask again.
    /// `GatewayLink` keeps the gateway up by the same rule.
    static func shouldEnsure(unreachableSince: Date?, lastEnsure: Date?, lastEnsureFailed: Bool = false,
                             now: Date, interval: TimeInterval = ensureInterval) -> Bool {
        if lastEnsureFailed, let last = lastEnsure {
            return now.timeIntervalSince(last) >= interval
        }
        guard let since = unreachableSince, now.timeIntervalSince(since) >= 4 else { return false }
        guard let last = lastEnsure else { return true }
        return now.timeIntervalSince(last) >= interval
    }

    /// The core's `#n` for the pane on this seahelmd session, if it has one.
    func handle(forSession key: String?) -> Int? {
        guard let key, !key.isEmpty else { return nil }
        return handles[key]
    }

    /// The core's session for a worktree the app is about to give its first
    /// pane, taken once.
    func takeAdoptableSession(forWorktree path: String) -> String? {
        adoptable.removeValue(forKey: path)
    }

    private func sync() {
        guard !syncing, !stopped else { return }
        syncing = true
        let panes = self.panes()
        let worktrees = self.worktrees()
        let layouts = self.layouts()
        DispatchQueue.global(qos: .utility).async { [weak self] in
            _ = CoreSocketClient.call("worktrees.set", ["paths": worktrees])
            _ = CoreSocketClient.call("layouts.set", ["client": "macos", "layouts": layouts])
            let synced = CoreSocketClient.call("pane.sync", ["panes": panes])
            let listed = CoreSocketClient.call("pane.list")
            DispatchQueue.main.async {
                guard let self else { return }
                self.syncing = false
                guard case .success = synced, case .success(let list) = listed else {
                    self.reachable = false
                    if self.unreachableSince == nil { self.unreachableSince = Date() }
                    if Self.shouldEnsure(unreachableSince: self.unreachableSince, lastEnsure: self.lastEnsure,
                                         lastEnsureFailed: self.ensureFailed, now: Date()) {
                        self.ensure()
                    }
                    return
                }
                self.reachable = true
                self.unreachableSince = nil
                if Self.shouldEnsure(unreachableSince: nil, lastEnsure: self.lastEnsure,
                                     lastEnsureFailed: self.ensureFailed, now: Date()) {
                    NSLog("[CoreLink] the last seahelm-core ensure failed; again")
                    self.ensure()
                }
                let rows = list["panes"] as? [[String: Any]] ?? []
                let (handles, adoptable) = Self.read(rows, appSessions: Set(panes.compactMap { $0["pane_session_key"] as? String }))
                self.handles = handles
                self.adoptable = adoptable
            }
        }
    }

    /// From the core's `pane.list`: every pane's handle, and per worktree a
    /// session the app has no pane on.
    static func read(_ rows: [[String: Any]], appSessions: Set<String>) -> (handles: [String: Int], adoptable: [String: String]) {
        var handles: [String: Int] = [:]
        var adoptable: [String: String] = [:]
        for row in rows {
            guard let key = row["pane_session_key"] as? String, !key.isEmpty else { continue }
            if let handle = (row["handle"] as? NSNumber)?.intValue { handles[key] = handle }
            if !appSessions.contains(key), let path = row["worktree_path"] as? String, adoptable[path] == nil {
                adoptable[path] = key
            }
        }
        return (handles, adoptable)
    }
}
