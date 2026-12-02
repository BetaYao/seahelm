import AppKit

/// Bridges the control API to seahelm's live state: Fleet for pane inventory
/// and StationRegistry for terminal reads.
final class SeahelmControlDataSource: ControlDataSource {

    /// The shared inbound-event sink (same closure the HTTP webhook used).

    /// Set by the owner (TabCoordinator) to perform a split on the main thread.
    /// (targetStationId, axis, focus) → new station id, or nil if unsplittable.
    var splitHandler: ((String?, SplitAxis, Bool) -> String?)?
    /// Owner-set layout export/apply, run on the main thread.
    var exportLayoutHandler: (() -> [String: Any]?)?
    var applyLayoutHandler: ((LayoutNode) -> Bool)?
    /// (targetStationId, mode) → zoomed-after, or nil if the pane isn't found.
    var zoomHandler: ((String?, String) -> TerminalCoordinator.ZoomResult)?
    /// `app.update`: (install, done) on the main thread; `UpdateCoordinator.runUnattended`.
    /// Static, so the window's updater can plug in whenever it is set up.
    static var updateHandler: ((Bool, @escaping (UpdateRunOutcome) -> Void) -> Void)?
    /// `canvas.open`: show a canvas file in the Browser of the worktree it is
    /// in (main thread), answering that worktree, nil when no worktree the
    /// window shows holds it. Set by the window.
    static var canvasOpenHandler: ((String) -> String?)?
    /// Close a pane by station id (main thread). Returns whether it was closed.
    var closeHandler: ((String) -> Bool)?
    /// (stationId, worktreePath) -> moved. Re-files a live pane under another
    /// worktree without recreating it.
    var moveHandler: ((String, String) -> Bool)?
    /// (stationId, worktreePath or nil, done) — fork a pane's session into another
    /// worktree; `done` gets the new pane's station id. Called on main.
    var forkHandler: ((String, String?, @escaping (Result<String, PaneForkError>) -> Void) -> Void)?
    /// Focus a pane by station id (main thread). Returns whether it was focused.
    var focusHandler: ((String) -> Bool)?
    /// Sleep/wake panes by station id (nil = all but the focused one), on the
    /// main thread. Each returns the ids actually affected.
    var sleepHandler: ((String?) -> [String])?
    var wakeHandler: ((String?) -> [String])?
    /// Owner-set window mirroring, run on the main thread: the live split trees
    /// and the dashboard's grouping for a given mode.
    var liveLayoutsHandler: (() -> [String: [String: Any]])?
    var worktreeGroupsHandler: ((String) -> [[String: Any]])?
    /// Owner-set, main thread: the projects a worktree can start in.
    var repoPathsHandler: (() -> [String])?
    /// Owner-set, main thread: start a worktree (repo, agent, prompt) and call
    /// back with its path, or nil when it could not be created.
    var createWorktreeHandler: ((String, AgentType, String, @escaping (String?) -> Void) -> Void)?
    /// First Mate's gated calls (main thread — the policy reads UI state).
    /// A worktree's Delete, by path (main thread).
    /// Delete a worktree with no one at the Mac; calls back with what happened.
    var deleteWorktreeHandler: ((String, @escaping (Result<[String: Any], ControlCreateError>) -> Void) -> Void)?
    var firstMateStateHandler: (() -> [String: Any]?)?
    /// A remote client showed a pane (main thread — it redraws the fleet).
    var paneSeenHandler: ((String) -> Bool)?

    init() {
    }

    func snapshotPanes() -> [PaneSnapshot] {
        snapshotPanes(includingMemory: false)
    }

    func snapshotPanes(includingMemory: Bool) -> [PaneSnapshot] {
        // Probe once for the whole list, not once per pane: `seahelmd list` and the
        // process-table walk are the expensive part, and every pane reads from
        // the same two snapshots.
        let memoryBySessionKey = includingMemory ? sessionMemoryBySessionKey() : [:]

        return Fleet.shared.allPanes()
            .filter { !FirstMatePane.isFirstMate(worktreePath: $0.worktreePath) }
            .map { s in
            let station = StationRegistry.shared.station(forId: s.id)
            let osc = station?.oscTitle ?? ""
            let title = osc.isEmpty ? (station?.persistedTitle ?? "") : osc
            // The header's own fast path (MainWindowController.handlePaneDidAcquireFocus),
            // not PaneTitleResolver.title: that one reads transcripts and writes
            // back to the station, and this runs off the main thread.
            let persisted = station?.persistedTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let displayTitle = PaneTitleResolver.singleLine(
                PaneTitleResolver.displayOscTitle(osc, worktreePath: s.worktreePath,
                                                  pwd: station?.pwd ?? "") ?? persisted)
            let sessionKey = station?.paneSessionKey ?? ""
            let memory = memoryBySessionKey[sessionKey]
            return PaneSnapshot(
                paneId: s.id,
                worktreePath: s.worktreePath,
                branch: s.branch,
                project: s.project,
                agentType: s.agentType.rawValue,
                status: s.status.rawValue,
                lastMessage: s.lastMessage,
                paneSessionKey: sessionKey,
                title: title,
                displayTitle: displayTitle,
                memoryBytes: memory?.totalBytes,
                agentMemoryBytes: memory?.agentBytes,
                processName: memory?.processName,
                unseen: s.unseenCompletion
            )
        }
    }

    /// Resident memory per seahelmd session, keyed by session name (a pane's
    /// `paneSessionKey`). Empty when seahelmd isn't the backend or the probe fails —
    /// memory is best-effort detail and must never break `pane.list`.
    private func sessionMemoryBySessionKey() -> [String: ProcessProbe.SessionMemory] {
        guard let listOutput = SeahelmdLocator.listOutput() else {
            return [:]
        }
        let sessions = SessionManager.parseSeahelmdSessions(listOutput: listOutput)
            .filter { $0.pid != nil }
        guard !sessions.isEmpty else { return [:] }
        let procs = ProcessProbe.allProcesses()
        guard !procs.isEmpty else { return [:] }
        let manifests = ManifestStore.shared.all

        var result: [String: ProcessProbe.SessionMemory] = [:]
        for session in sessions {
            guard let pid = session.pid else { continue }
            result[session.name] = ProcessProbe.memory(
                rootPid: Int32(pid), in: procs, manifests: manifests
            )
        }
        return result
    }

    func readPane(paneId: String, source: String, lines: Int) -> String? {
        guard let station = station(for: paneId) else { return nil }
        // Ghostty reads must go through the surface; readViewportText already
        // takes the ghosttyLock internally.
        guard let text = station.readViewportText() else { return "" }
        guard lines > 0 else { return text }
        let all = text.components(separatedBy: "\n")
        return all.count <= lines ? text : all.suffix(lines).joined(separator: "\n")
    }

    func sendText(paneId: String, text: String, enter: Bool) -> Bool {
        guard let station = station(for: paneId) else { return false }
        // A pane whose tab was never opened has a Station but no surface, and
        // the writes below silently no-op. Reporting success for that is worse
        // than failing: callers believe an agent was told something it never
        // heard. Deliver through the persistent session instead.
        guard station.canDeliverInput else {
            guard let key = station.paneSessionKey, !key.isEmpty, !text.isEmpty else { return false }
            return SeahelmdChannel(paneSessionKey: key).sendPrompt(text)
        }
        runOnMain {
            if !text.isEmpty { station.sendText(text) }
            guard enter else { return }
            // Not in the same burst — see `Station.enterSubmitDelay`. Sending
            // both together leaves the text sitting unsent in the composer.
            if text.isEmpty {
                station.sendEnterKey()
            } else {
                DispatchQueue.main.asyncAfter(deadline: .now() + Station.enterSubmitDelay) {
                    station.sendEnterKey()
                }
            }
        }
        return true
    }

    /// Replays a key list in order. Enter is spaced off whatever preceded it for
    /// the same reason `sendText` is: `["up", "enter"]` submits the wrong thing
    /// if the TUI is still ingesting the arrow when the Return lands.
    func sendKeys(paneId: String, keys: [String]) -> Bool {
        guard let station = station(for: paneId) else { return false }
        // Same as `sendText`: with no surface the writes below do nothing, and
        // claiming otherwise tells the caller a key was pressed that wasn't.
        guard station.canDeliverInput else {
            guard let sessionKey = station.paneSessionKey, !sessionKey.isEmpty else { return false }
            return Station.pressKeys(keys, viaSession: sessionKey)
        }
        runOnMain { station.pressKeysOnSurface(keys) }
        return true
    }

    func paneStatus(paneId: String) -> String? {
        guard let sid = station(for: paneId)?.id else { return nil }
        return Fleet.shared.pane(for: sid)?.status.rawValue
    }

    func paneOptions(paneId: String) -> [[String: Any]]? {
        guard let station = station(for: paneId) else { return nil }
        let text = station.readViewportText() ?? ""
        return ChoiceOptionParser.parse(text).map {
            ["index": $0.index, "label": $0.label, "selected": $0.selected]
        }
    }

    func splitPane(paneId: String?, direction: String, focus: Bool) -> String? {
        guard let splitHandler else { return nil }
        // right/left place panes side by side; down/up stack them.
        let axis: SplitAxis = (direction == "down" || direction == "up") ? .vertical : .horizontal
        // Resolve session-name references to the canonical station id the split
        // machinery keys on; nil = split the focused pane.
        let targetStationId = paneId.flatMap { station(for: $0)?.id }
        if paneId != nil && targetStationId == nil { return nil }
        var newId: String?
        runOnMain { newId = splitHandler(targetStationId, axis, focus) }
        return newId
    }

    func closePane(paneId: String) -> Bool {
        guard let sid = station(for: paneId)?.id, let closeHandler else { return false }
        var ok = false
        runOnMain { ok = closeHandler(sid) }
        return ok
    }

    func focusPane(paneId: String) -> Bool {
        guard let sid = station(for: paneId)?.id, let focusHandler else { return false }
        var ok = false
        runOnMain { ok = focusHandler(sid) }
        return ok
    }

    func movePane(paneId: String, worktreePath: String) -> Bool {
        guard let sid = station(for: paneId)?.id, let moveHandler else { return false }
        var ok = false
        runOnMain { ok = moveHandler(sid, worktreePath) }
        return ok
    }

    func forkPane(paneId: String, worktreePath: String?) -> Result<[String: Any], PaneForkError> {
        // Waits for the fork's seahelmd session to come up, so a caller on main would wait on itself.
        guard !Thread.isMainThread, let fork = forkHandler,
              let sid = station(for: paneId)?.id else { return .failure(.unknownPane) }
        let done = DispatchSemaphore(value: 0)
        var outcome: Result<String, PaneForkError> = .failure(.launchFailed)
        DispatchQueue.main.async {
            fork(sid, worktreePath) { outcome = $0; done.signal() }
        }
        guard done.wait(timeout: .now() + 30) == .success else { return .failure(.launchFailed) }
        return outcome.map { newId in
            var result: [String: Any] = ["forked": true, "pane_id": newId]
            if let key = StationRegistry.shared.station(forId: newId)?.paneSessionKey {
                result["pane_session_key"] = key
            }
            return result
        }
    }

    func sleepPane(paneId: String?) -> [String]? {
        dispatchPaneLifecycle(paneId: paneId, handler: sleepHandler)
    }

    func wakePane(paneId: String?) -> [String]? {
        dispatchPaneLifecycle(paneId: paneId, handler: wakeHandler)
    }

    /// Shared resolve-then-run for sleep/wake: a named pane must exist (nil ⇒
    /// "not found" for the caller), while nil means "all" and is passed through.
    private func dispatchPaneLifecycle(paneId: String?, handler: ((String?) -> [String])?) -> [String]? {
        guard let handler else { return nil }
        let sid = paneId.flatMap { station(for: $0)?.id }
        if paneId != nil && sid == nil { return nil }
        var affected: [String] = []
        runOnMain { affected = handler(sid) }
        return affected
    }

    func memoryStats() -> [String: Any]? {
        MemoryProbe.stats()
    }

    func runUpdate(install: Bool, timeout: TimeInterval) -> Result<[String: Any], ControlUpdateError> {
        guard !Thread.isMainThread else { return .failure(.unavailable) }
        guard let run = Self.updateHandler else { return .failure(.unavailable) }
        let done = DispatchSemaphore(value: 0)
        let lock = NSLock()
        var outcome: UpdateRunOutcome?
        DispatchQueue.main.async {
            run(install) { o in
                lock.lock()
                defer { lock.unlock() }
                guard outcome == nil else { return }
                outcome = o
                done.signal()
            }
        }
        guard done.wait(timeout: .now() + timeout) == .success else { return .failure(.timedOut) }
        lock.lock()
        defer { lock.unlock() }
        return Self.updateReply(outcome ?? .failed("no answer"), current: Bundle.main.shortVersionString)
    }

    /// `app.update`'s reply for an outcome.
    static func updateReply(_ outcome: UpdateRunOutcome, current: String) -> Result<[String: Any], ControlUpdateError> {
        switch outcome {
        case .upToDate: return .success(["current": current, "latest": current, "available": false])
        case .available(let v): return .success(["current": current, "latest": v, "available": true])
        case .installing(let v): return .success(["current": current, "installing": v, "relaunching": true])
        case .unavailable: return .failure(.unavailable)
        case .busy: return .failure(.busy)
        case .failed(let why): return .failure(.failed(why))
        }
    }

    // MARK: Canvas

    func canvasOpen(path: String) -> Result<[String: Any], ControlCanvasError> {
        onMain(timeout: 10) { done in
            guard let open = Self.canvasOpenHandler else { return done(.failure(.unavailable)) }
            if !FileManager.default.fileExists(atPath: path) {
                do {
                    try FileManager.default.createDirectory(
                        atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
                    try CanvasFile.emptyScene.write(toFile: path, atomically: true, encoding: .utf8)
                } catch {
                    return done(.failure(.failed("cannot create \(path): \(error.localizedDescription)")))
                }
            }
            guard let worktree = open(path) else { return done(.failure(.notInWorktree(path))) }
            done(.success(["opened": true, "path": path, "worktree_path": worktree]))
        }
    }

    func canvasAdd(path: String, input: CanvasRenderer.Input, open: Bool, timeout: TimeInterval)
        -> Result<[String: Any], ControlCanvasError> {
        let added: Result<[String: Any], ControlCanvasError> = onMain(timeout: timeout) { done in
            CanvasRenderer.shared.add(input, to: path) { result in
                done(result.map { ["added": $0, "path": path] }.mapError { .failed($0.message) })
            }
        }
        guard open, case .success(var reply) = added else { return added }
        switch canvasOpen(path: path) {
        case .success(let opened): reply["worktree_path"] = opened["worktree_path"]; reply["opened"] = true
        case .failure(let e): reply["opened"] = false; reply["open_error"] = e.message
        }
        return .success(reply)
    }

    func canvasPNG(path: String, out: String, scale: Double, dark: Bool, timeout: TimeInterval)
        -> Result<[String: Any], ControlCanvasError> {
        onMain(timeout: timeout) { done in
            CanvasRenderer.shared.png(of: path, scale: scale, dark: dark) { result in
                switch result {
                case .failure(let f):
                    done(.failure(.failed(f.message)))
                case .success(let data):
                    do {
                        try FileManager.default.createDirectory(
                            atPath: (out as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
                        try data.write(to: URL(fileURLWithPath: out), options: .atomic)
                    } catch {
                        return done(.failure(.failed("cannot write \(out): \(error.localizedDescription)")))
                    }
                    var reply: [String: Any] = ["path": out, "bytes": data.count]
                    if let rep = NSBitmapImageRep(data: data) {
                        reply["width"] = rep.pixelsWide
                        reply["height"] = rep.pixelsHigh
                    }
                    done(.success(reply))
                }
            }
        }
    }

    /// Run `work` on the main thread and wait for its one answer.
    private func onMain<T>(timeout: TimeInterval,
                           _ work: @escaping (@escaping (Result<T, ControlCanvasError>) -> Void) -> Void)
        -> Result<T, ControlCanvasError> {
        guard !Thread.isMainThread else { return .failure(.unavailable) }
        let done = DispatchSemaphore(value: 0)
        let lock = NSLock()
        var outcome: Result<T, ControlCanvasError>?
        DispatchQueue.main.async {
            work { result in
                lock.lock()
                defer { lock.unlock() }
                guard outcome == nil else { return }
                outcome = result
                done.signal()
            }
        }
        guard done.wait(timeout: .now() + timeout) == .success else { return .failure(.timedOut) }
        lock.lock()
        defer { lock.unlock() }
        return outcome ?? .failure(.unavailable)
    }

    func messageSnapshot(paneId: String?) -> [[String: Any]] {
        CoreMessages.shared.snapshot(paneId: paneId).map(\.dict)
    }

    func messageHistory(paneId: String, beforeSeq: UInt64, limit: Int) -> [String: Any] {
        let page = CoreMessages.shared.history(paneId: paneId, beforeSeq: beforeSeq, limit: limit)
        return ["messages": page.events.map(\.dict), "has_more": page.hasMore]
    }

    /// Why the pane has the status it has: seahelm-core decides, so it is
    /// the core's `pane.explain`. Blocking (a socket call).
    func explainPane(paneId: String) -> [String: Any]? {
        let key = StationRegistry.shared.station(forId: paneId)?.paneSessionKey ?? paneId
        guard case .success(let r) = CoreSocketClient.call("pane.explain", ["pane_id": key]) else { return nil }
        return r
    }

    func zoomPane(paneId: String?, mode: String) -> [String: Any]? {
        guard let h = zoomHandler else { return nil }
        let sid = paneId.flatMap { station(for: $0)?.id }
        if paneId != nil && sid == nil { return nil }  // named but not found
        var result = TerminalCoordinator.ZoomResult.notFound
        runOnMain { result = h(sid, mode) }
        switch result {
        case .zoomed(let z): return ["zoomed": z]
        case .refused(let reason): return ["refused": reason]
        case .notFound: return nil
        }
    }

    func exportLayout() -> [String: Any]? {
        guard let h = exportLayoutHandler else { return nil }
        var r: [String: Any]?
        runOnMain { r = h() }
        return r
    }

    func applyLayout(root: [String: Any]) -> Bool {
        guard let node = LayoutNode(dict: root), let h = applyLayoutHandler else { return false }
        var ok = false
        runOnMain { ok = h(node) }
        return ok
    }

    /// Resolve a pane reference that may be a per-instance station id OR the
    /// stable seahelmd session name agents receive as SEAHELM_PANE_ID.
    /// Offer the command to the pane's shell and wait for it (`ShellRunIntegration`):
    /// check the shell is at its prompt, spool the command, press the widget's
    /// key, see whether the shell took it or found a draft, then wait for the
    /// prompt to come back. Everything goes through the session and the spool,
    /// so a pane that is not on screen works the same.
    func execInPane(paneId: String, command: String, timeout: TimeInterval) -> Result<[String: Any], PaneExecError> {
        guard !Thread.isMainThread else { return .failure(.unavailable) }
        guard let station = station(for: paneId) else { return .failure(.unknownPane) }
        guard station.backend == "seahelmd", let session = station.paneSessionKey, !session.isEmpty else {
            return .failure(.noSession)
        }
        let fm = FileManager.default
        func spool(_ kind: ShellRunIntegration.Spool) -> URL {
            ShellRunIntegration.spoolFile(kind, session: session)
        }
        func read(_ kind: ShellRunIntegration.Spool) -> String? {
            try? String(contentsOf: spool(kind), encoding: .utf8)
        }
        guard fm.fileExists(atPath: spool(.ready).path) else { return .failure(.noIntegration) }
        guard read(.prompt).flatMap(ShellRunIntegration.parsePrompt) != nil else { return .failure(.notAtPrompt) }
        guard Self.execBusy.claim(session) else { return .failure(.busy) }
        defer { Self.execBusy.release(session) }
        func abandon(_ error: PaneExecError) -> Result<[String: Any], PaneExecError> {
            for kind in [ShellRunIntegration.Spool.command, .claimed, .refused] { try? fm.removeItem(at: spool(kind)) }
            return .failure(error)
        }

        try? fm.removeItem(at: spool(.claimed))
        try? fm.removeItem(at: spool(.refused))
        guard fm.createFile(atPath: spool(.command).path, contents: Data(command.utf8),
                            attributes: [.posixPermissions: 0o600]),
              SeahelmdChannel(paneSessionKey: session).sendRaw(ShellRunIntegration.triggerSequence) else {
            return abandon(.notTaken)
        }

        // The widget answers within a keystroke; allow for a slow zle.
        var claim: (sequence: Int, promptLines: Int)?
        let answerBy = Date().addingTimeInterval(3)
        while Date() < answerBy {
            if let parsed = read(.claimed).flatMap(ShellRunIntegration.parseClaim) {
                claim = parsed
                try? fm.removeItem(at: spool(.claimed))
                break
            }
            if fm.fileExists(atPath: spool(.refused).path) { return abandon(.unsentInput) }
            Thread.sleep(forTimeInterval: 0.05)
        }
        guard let claim else { return abandon(.notTaken) }

        // Done when the prompt comes back past the one the command was taken at.
        let started = Date()
        var status: Int?
        while Date().timeIntervalSince(started) < timeout {
            if let prompt = read(.prompt).flatMap(ShellRunIntegration.parsePrompt), prompt.sequence > claim.sequence {
                status = prompt.status
                break
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
        guard let status else { return .failure(.timedOut(seconds: Int(timeout.rounded()))) }
        let elapsed = Date().timeIntervalSince(started)

        let history = SeahelmdChannel(paneSessionKey: session).readOutput(lines: Self.execHistoryLines) ?? ""
        let output = PaneExecOutput.extract(history: history, command: command, promptLines: claim.promptLines)
        return .success([
            "pane_id": station.id,
            "exit_code": status,
            "duration_ms": Int(elapsed * 1000),
            "output": output.text,
            "truncated": output.truncated,
        ])
    }

    /// Sessions with an exec in flight: one at a time per shell.
    private static let execBusy = ExecBusySet()

    private final class ExecBusySet {
        private let lock = NSLock()
        private var sessions: Set<String> = []
        func claim(_ session: String) -> Bool {
            lock.lock(); defer { lock.unlock() }
            return sessions.insert(session).inserted
        }
        func release(_ session: String) {
            lock.lock(); sessions.remove(session); lock.unlock()
        }
    }

    /// Enough scrollback for a test run's output; past this `truncated` says so.
    private static let execHistoryLines = 2000

    func notePresence(callerPaneId: String, targetPaneId: String, note: String?) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let caller = self.station(for: callerPaneId),
                  let target = self.station(for: targetPaneId) else { return }
            PanePresence.shared.note(target: target.id, entry: PresenceEntry(
                originStationId: caller.id, actor: Self.presenceActor(caller),
                note: PresenceLedger.cleanNote(note)))
        }
    }

    /// "Claude Code #7": the agent in the calling pane and the core's handle
    /// for it — the same `#n` chat commands take. A pane with no agent is
    /// "Pane #7"; one the core has not numbered yet goes without.
    static func presenceActor(_ station: Station) -> String {
        let agent = Fleet.shared.pane(for: station.id)?.agentType
        return actorName(agent: agent?.isAIAgent == true ? agent?.displayName : nil,
                         handle: CoreLink.shared.handle(forSession: station.paneSessionKey))
    }

    static func actorName(agent: String?, handle: Int?) -> String {
        [agent ?? "Pane", handle.map { "#\($0)" }].compactMap { $0 }.joined(separator: " ")
    }

    private func station(for paneId: String) -> Station? {
        StationRegistry.shared.station(forId: paneId)
            ?? StationRegistry.shared.station(forSessionName: paneId)
    }

    /// Ghostty input must run on the main thread; the control socket serves each
    /// request on its own background thread.
    private func runOnMain(_ block: @escaping () -> Void) {
        if Thread.isMainThread { block() } else { DispatchQueue.main.sync(execute: block) }
    }
}

// MARK: - Window mirroring

extension SeahelmControlDataSource {
    func liveLayouts() -> [String: [String: Any]]? {
        guard let h = liveLayoutsHandler else { return nil }
        var out: [String: [String: Any]] = [:]
        runOnMain { out = h() }
        return out
    }

    func worktreeGroups(mode: String) -> [[String: Any]]? {
        guard let h = worktreeGroupsHandler else { return nil }
        var out: [[String: Any]] = []
        runOnMain { out = h(mode) }
        return out
    }
}

extension SeahelmControlDataSource {
    func worktreeCreateOptions() -> [String: Any]? {
        guard let h = repoPathsHandler, createWorktreeHandler != nil else { return nil }
        var paths: [String] = []
        runOnMain { paths = h() }
        let repos = paths.map { ["name": URL(fileURLWithPath: $0).lastPathComponent, "path": $0] }
            .sorted { ($0["name"] ?? "").localizedCaseInsensitiveCompare($1["name"] ?? "") == .orderedAscending }
        // Installed ones only: offering an agent the Mac cannot run would make
        // a worktree whose pane just says "command not found".
        let installed = AgentDetector.scan().filter(\.detected).map(\.type)
        let agents = WorktreeAgentTypeStore.lastChosenFirst(installed,
                                                            lastChosen: WorktreeAgentTypeStore.shared.lastChosen)
            .map { ["id": $0.rawValue, "label": $0.displayName] }
        return ["repos": repos, "agents": agents]
    }

    func createWorktree(repoPath: String, agentType: AgentType, prompt: String)
        -> Result<[String: Any], ControlCreateError> {
        // Blocks until git is done, so a caller on main would wait on itself.
        guard !Thread.isMainThread, let create = createWorktreeHandler,
              let repos = repoPathsHandler else { return .failure(.unavailable) }
        var known: [String] = []
        runOnMain { known = repos() }
        guard known.contains(repoPath) else { return .failure(.unknownRepo) }
        let done = DispatchSemaphore(value: 0)
        var created: String?
        DispatchQueue.main.async {
            create(repoPath, agentType, prompt) { path in created = path; done.signal() }
        }
        // `git worktree add` in a large repo takes seconds, not minutes.
        guard done.wait(timeout: .now() + 90) == .success else { return .failure(.timedOut) }
        guard let path = created else { return .failure(.failed("couldn't create the worktree")) }
        // Made for a caller on the control socket (`seahelm worktree create`,
        // usually an agent), not by the user at the window: seahelm-core
        // marks its panes so seahelm-web opens them on the timeline.
        DispatchQueue.global(qos: .utility).async {
            _ = CoreSocketClient.call("worktree.made", ["worktree_path": path])
        }
        return .success([
            "worktree_path": path,
            "pane_session_key": SessionManager.persistentSessionName(for: path),
        ])
    }


    func firstMateState() -> [String: Any]? {
        guard let h = firstMateStateHandler else { return nil }
        var state: [String: Any]?
        runOnMain { state = h() }
        return state
    }




    /// Waits for the delete to finish (git can take a while on a big checkout),
    /// so the caller hears whether the worktree is gone rather than that it
    /// was asked for. Blocks — never on main.
    func deleteWorktree(path: String) -> Result<[String: Any], ControlCreateError> {
        guard !Thread.isMainThread, let h = deleteWorktreeHandler else { return .failure(.unavailable) }
        let done = DispatchSemaphore(value: 0)
        var result: Result<[String: Any], ControlCreateError> = .failure(.timedOut)
        DispatchQueue.main.async {
            h(path) { outcome in result = outcome; done.signal() }
        }
        guard done.wait(timeout: .now() + 180) == .success else { return .failure(.timedOut) }
        return result
    }

    func markPaneSeen(paneId: String) -> Bool {
        guard let h = paneSeenHandler else { return false }
        var ok = false
        runOnMain { ok = h(paneId) }
        return ok
    }
}
