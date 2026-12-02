import XCTest
@testable import seahelm

private final class FakeDataSource: ControlDataSource {
    var panes: [PaneSnapshot] = []
    var reads: [String: String] = [:]
    var ingested: [[String: Any]] = []
    var sentText: [(pane: String, text: String, enter: Bool)] = []
    var sentKeys: [(pane: String, keys: [String])] = []
    var statuses: [String: String] = [:]
    var knownPanes: Set<String> = []
    /// Records what the router asked for, so tests can assert the opt-in flag
    /// actually reaches the data source rather than being silently dropped.
    var memoryRequests: [Bool] = []
    func snapshotPanes() -> [PaneSnapshot] { panes }
    func snapshotPanes(includingMemory: Bool) -> [PaneSnapshot] {
        memoryRequests.append(includingMemory)
        return panes
    }
    func readPane(paneId: String, source: String, lines: Int) -> String? { reads[paneId] }
    func ingestHook(json: [String: Any]) { ingested.append(json) }
    func sendText(paneId: String, text: String, enter: Bool) -> Bool {
        guard knownPanes.contains(paneId) else { return false }
        sentText.append((paneId, text, enter)); return true
    }
    func sendKeys(paneId: String, keys: [String]) -> Bool {
        guard knownPanes.contains(paneId) else { return false }
        sentKeys.append((paneId, keys)); return true
    }
    func paneStatus(paneId: String) -> String? { statuses[paneId] }
    var splitCalls: [(pane: String?, direction: String, focus: Bool)] = []
    var splitResult: String? = "new-pane"
    func splitPane(paneId: String?, direction: String, focus: Bool) -> String? {
        splitCalls.append((paneId, direction, focus)); return splitResult
    }
    var closed: [String] = []
    var focused: [String] = []
    var mutableOk = true
    func closePane(paneId: String) -> Bool { closed.append(paneId); return mutableOk }
    func focusPane(paneId: String) -> Bool { focused.append(paneId); return mutableOk }
    var explains: [String: [String: Any]] = [:]
    func explainPane(paneId: String) -> [String: Any]? { explains[paneId] }
    var options: [String: [[String: Any]]] = [:]
    var knownForOptions: Set<String> = []
    func paneOptions(paneId: String) -> [[String: Any]]? {
        knownForOptions.contains(paneId) ? (options[paneId] ?? []) : nil
    }
    var exportResult: [String: Any]?
    var appliedRoots: [[String: Any]] = []
    var applyOk = true
    func exportLayout() -> [String: Any]? { exportResult }
    func applyLayout(root: [String: Any]) -> Bool { appliedRoots.append(root); return applyOk }
    var zoomCalls: [(pane: String?, mode: String)] = []
    var zoomResult: [String: Any]? = ["zoomed": true]
    func zoomPane(paneId: String?, mode: String) -> [String: Any]? {
        zoomCalls.append((paneId, mode)); return zoomResult
    }
    var sleepCalls: [String?] = []
    var wakeCalls: [String?] = []
    var sleepResult: [String]? = ["p1"]
    var wakeResult: [String]? = ["p1"]
    func sleepPane(paneId: String?) -> [String]? { sleepCalls.append(paneId); return sleepResult }
    func wakePane(paneId: String?) -> [String]? { wakeCalls.append(paneId); return wakeResult }
    var memory: [String: Any]? = ["phys_footprint": 123]
    func memoryStats() -> [String: Any]? { memory }
    var creates: [(repo: String, agent: AgentType, prompt: String)] = []
    var createResult: Result<[String: Any], ControlCreateError> = .success(["worktree_path": "/wt/new"])
    func createWorktree(repoPath: String, agentType: AgentType, prompt: String)
        -> Result<[String: Any], ControlCreateError> {
        creates.append((repoPath, agentType, prompt)); return createResult
    }
    var updates: [(install: Bool, timeout: TimeInterval)] = []
    var updateResult: Result<[String: Any], ControlUpdateError> = .success(["available": false])
    func runUpdate(install: Bool, timeout: TimeInterval) -> Result<[String: Any], ControlUpdateError> {
        updates.append((install, timeout)); return updateResult
    }
    var canvasCalls: [String] = []
    var canvasInputs: [CanvasRenderer.Input] = []
    func canvasOpen(path: String) -> Result<[String: Any], ControlCanvasError> {
        canvasCalls.append("open \(path)"); return .success(["opened": true])
    }
    func canvasAdd(path: String, input: CanvasRenderer.Input, open: Bool, timeout: TimeInterval)
        -> Result<[String: Any], ControlCanvasError> {
        canvasCalls.append("add \(path) open=\(open)"); canvasInputs.append(input)
        return .success(["added": 3])
    }
    func canvasPNG(path: String, out: String, scale: Double, dark: Bool, timeout: TimeInterval)
        -> Result<[String: Any], ControlCanvasError> {
        canvasCalls.append("png \(path) \(out) \(scale) \(dark)"); return .success(["path": out])
    }
}

final class ControlRouterTests: XCTestCase {

    private func router() -> (ControlRouter, FakeDataSource) {
        let ds = FakeDataSource()
        return (ControlRouter(dataSource: ds), ds)
    }

    func testPing() {
        let (r, _) = router()
        guard case .ok(let d) = r.handle(method: "ping", params: [:]) else { return XCTFail() }
        XCTAssertEqual(d["pong"] as? Bool, true)
        XCTAssertNotNil(d["version"] as? String, "seahelm update waits for the new version on ping")
    }

    func testAppUpdateChecksUnlessToldToInstall() {
        let (r, ds) = router()
        guard case .ok = r.handle(method: "app.update", params: [:]) else { return XCTFail() }
        guard case .ok = r.handle(method: "app.update", params: ["install": true, "timeout_ms": 5000.0]) else { return XCTFail() }
        XCTAssertEqual(ds.updates.map(\.install), [false, true])
        XCTAssertEqual(ds.updates.map(\.timeout), [60, 5])
    }

    func testCanvasCallsNameAnExcalidrawFileByAbsolutePath() {
        let (r, ds) = router()
        for bad: [String: Any] in [[:], ["path": "rel/a.excalidraw"], ["path": "/w/notes.md"]] {
            guard case .error(let code, _) = r.handle(method: "canvas.open", params: bad) else { return XCTFail("\(bad)") }
            XCTAssertEqual(code, ControlError.invalidParams)
        }
        guard case .ok = r.handle(method: "canvas.open", params: ["path": "/w/x/../a.excalidraw"]) else { return XCTFail() }
        XCTAssertEqual(ds.canvasCalls, ["open /w/a.excalidraw"], "the path is standardized")
    }

    func testCanvasAddTakesMermaidOrElementsWithinALimit() {
        let (r, ds) = router()
        guard case .error = r.handle(method: "canvas.add", params: ["path": "/w/a.excalidraw"]) else { return XCTFail() }
        guard case .ok(let reply) = r.handle(method: "canvas.add",
                                             params: ["path": "/w/a.excalidraw", "mermaid": "flowchart LR\nA-->B", "open": true])
        else { return XCTFail() }
        XCTAssertEqual(reply["added"] as? Int, 3)
        guard case .ok = r.handle(method: "canvas.add", params: ["path": "/w/a.excalidraw", "elements": [["type": "ellipse"]]])
        else { return XCTFail() }
        XCTAssertEqual(ds.canvasCalls, ["add /w/a.excalidraw open=true", "add /w/a.excalidraw open=false"])
        let huge = String(repeating: "x", count: ControlRouter.maxCanvasInputBytes + 1)
        guard case .error(let code, _) = r.handle(method: "canvas.add", params: ["path": "/w/a.excalidraw", "mermaid": huge])
        else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testCanvasPNGWantsAnAbsolutePNGPathAndKeepsTheScaleSane() {
        let (r, ds) = router()
        guard case .error = r.handle(method: "canvas.png", params: ["path": "/w/a.excalidraw", "out": "a.png"]) else { return XCTFail() }
        guard case .error = r.handle(method: "canvas.png", params: ["path": "/w/a.excalidraw", "out": "/tmp/a.jpg"]) else { return XCTFail() }
        guard case .ok = r.handle(method: "canvas.png", params: ["path": "/w/a.excalidraw", "out": "/tmp/a.png", "scale": 40.0, "dark": true])
        else { return XCTFail() }
        XCTAssertEqual(ds.canvasCalls, ["png /w/a.excalidraw /tmp/a.png 4.0 true"])
    }

    func testTheFileGoesToTheDeepestWorktreeHoldingIt() {
        let worktrees = ["/r", "/r/.claude/worktrees/x", "/other"]
        XCTAssertEqual(DashboardViewController.worktree(holding: "/r/.claude/worktrees/x/a.excalidraw", among: worktrees),
                       "/r/.claude/worktrees/x")
        XCTAssertEqual(DashboardViewController.worktree(holding: "/r/docs/a.excalidraw", among: worktrees), "/r")
        XCTAssertNil(DashboardViewController.worktree(holding: "/rx/a.excalidraw", among: worktrees), "a prefix is not a parent")
    }

    func testAppUpdateFailuresKeepTheirMessage() {
        let (r, ds) = router()
        ds.updateResult = .failure(.busy)
        guard case .error(let code, let message) = r.handle(method: "app.update", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.updateFailed)
        XCTAssertTrue(message.contains("already"))
        ds.updateResult = .failure(.timedOut)
        guard case .error(let late, _) = r.handle(method: "app.update", params: ["install": true]) else { return XCTFail() }
        XCTAssertEqual(late, ControlError.timedOut)
    }

    func testUpdateReplySaysWhatTheOutcomeWas() {
        guard case .success(let up) = SeahelmControlDataSource.updateReply(.upToDate, current: "2.0.100") else { return XCTFail() }
        XCTAssertEqual(up["available"] as? Bool, false)
        XCTAssertEqual(up["latest"] as? String, "2.0.100")
        guard case .success(let new) = SeahelmControlDataSource.updateReply(.available(version: "2.0.101"), current: "2.0.100")
        else { return XCTFail() }
        XCTAssertEqual(new["available"] as? Bool, true)
        XCTAssertEqual(new["latest"] as? String, "2.0.101")
        guard case .success(let going) = SeahelmControlDataSource.updateReply(.installing(version: "2.0.101"), current: "2.0.100")
        else { return XCTFail() }
        XCTAssertEqual(going["installing"] as? String, "2.0.101")
        XCTAssertEqual(going["relaunching"] as? Bool, true)
        guard case .failure(.failed(let why)) = SeahelmControlDataSource.updateReply(.failed("no network"), current: "x")
        else { return XCTFail() }
        XCTAssertEqual(why, "no network")
    }

    func testWorktreeCreatePassesRepoAgentAndTrimmedPrompt() {
        let (r, ds) = router()
        guard case .ok(let d) = r.handle(method: "worktree.create",
            params: ["repo_path": "/repo", "agent_type": "codex", "prompt": "  fix the login bug \n"])
        else { return XCTFail() }
        XCTAssertEqual(d["worktree_path"] as? String, "/wt/new")
        XCTAssertEqual(ds.creates.first?.repo, "/repo")
        XCTAssertEqual(ds.creates.first?.agent, .codex)
        XCTAssertEqual(ds.creates.first?.prompt, "fix the login bug")
    }

    func testWorktreeCreateNeedsARepoAndAPrompt() {
        let (r, ds) = router()
        for params: [String: Any] in [["repo_path": "/repo", "prompt": "   "], ["prompt": "do it"]] {
            guard case .error(let code, _) = r.handle(method: "worktree.create", params: params)
            else { return XCTFail() }
            XCTAssertEqual(code, ControlError.invalidParams)
        }
        XCTAssertTrue(ds.creates.isEmpty)
    }

    /// Only an agent seahelm can launch; a shell job type is not one.
    func testWorktreeCreateRefusesAnAgentItCannotLaunch() {
        let (r, ds) = router()
        guard case .error(let code, _) = r.handle(method: "worktree.create",
            params: ["repo_path": "/repo", "agent_type": "npm", "prompt": "x"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
        XCTAssertTrue(ds.creates.isEmpty)
    }

    func testWorktreeCreateReportsTheFailure() {
        let (r, ds) = router()
        ds.createResult = .failure(.unknownRepo)
        guard case .error(let code, let message) = r.handle(method: "worktree.create",
            params: ["repo_path": "/nope", "prompt": "x"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
        XCTAssertEqual(message, ControlCreateError.unknownRepo.message)
    }

    func testUnknownMethod() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "bogus.x", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.methodNotFound)
    }

    func testSnapshot() {
        let (r, ds) = router()
        ds.panes = [PaneSnapshot(paneId: "t1", worktreePath: "/wt", branch: "main",
                                 project: "proj", agentType: "Claude Code", status: "Running",
                                 lastMessage: "hi")]
        guard case .ok(let d) = r.handle(method: "session.snapshot", params: [:]),
              let panes = d["panes"] as? [[String: Any]] else { return XCTFail() }
        XCTAssertEqual(panes.count, 1)
        XCTAssertEqual(panes[0]["pane_id"] as? String, "t1")
        XCTAssertEqual(panes[0]["status"] as? String, "Running")
        XCTAssertNil(panes[0]["display_title"], "no title yet: the client falls back to the agent's name")
    }

    func testSnapshotCarriesDisplayTitle() {
        let (r, ds) = router()
        ds.panes = [PaneSnapshot(paneId: "t1", worktreePath: "/wt", branch: "main",
                                 project: "proj", agentType: "Claude Code", status: "Running",
                                 lastMessage: "hi", title: "✳ Fix pane tabs",
                                 displayTitle: "Fix pane tabs")]
        guard case .ok(let d) = r.handle(method: "session.snapshot", params: [:]),
              let panes = d["panes"] as? [[String: Any]] else { return XCTFail() }
        XCTAssertEqual(panes[0]["title"] as? String, "✳ Fix pane tabs")
        XCTAssertEqual(panes[0]["display_title"] as? String, "Fix pane tabs")
    }

    func testReadPaneOk() {
        let (r, ds) = router()
        ds.reads["t1"] = "line1\nline2"
        guard case .ok(let d) = r.handle(method: "pane.read", params: ["pane_id": "t1"]) else { return XCTFail() }
        XCTAssertEqual(d["text"] as? String, "line1\nline2")
    }

    func testReadPaneMissingParam() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.read", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testReadPaneNotFound() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.read", params: ["pane_id": "nope"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }





    // MARK: - Write channel

    func testSendTextTypesWithoutEnter() {
        let (r, ds) = router()
        ds.knownPanes = ["t1"]
        guard case .ok(let d) = r.handle(method: "pane.send_text",
                params: ["pane_id": "t1", "text": "hello"]) else { return XCTFail() }
        XCTAssertEqual(d["sent"] as? Bool, true)
        XCTAssertEqual(ds.sentText.count, 1)
        XCTAssertEqual(ds.sentText[0].text, "hello")
        XCTAssertFalse(ds.sentText[0].enter)
    }

    func testRunSubmitsWithEnter() {
        let (r, ds) = router()
        ds.knownPanes = ["t1"]
        _ = r.handle(method: "pane.run", params: ["pane_id": "t1", "command": "npm test"])
        XCTAssertEqual(ds.sentText[0].text, "npm test")
        XCTAssertTrue(ds.sentText[0].enter)
    }

    func testSendTextUnknownPane() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.send_text",
                params: ["pane_id": "nope", "text": "x"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    func testSendKeysArray() {
        let (r, ds) = router()
        ds.knownPanes = ["t1"]
        _ = r.handle(method: "pane.send_keys", params: ["pane_id": "t1", "keys": ["escape", "ctrl+c"]])
        XCTAssertEqual(ds.sentKeys[0].keys, ["escape", "ctrl+c"])
    }

    func testSendKeysStringCoerced() {
        let (r, ds) = router()
        ds.knownPanes = ["t1"]
        _ = r.handle(method: "pane.send_keys", params: ["pane_id": "t1", "keys": "enter"])
        XCTAssertEqual(ds.sentKeys[0].keys, ["enter"])
    }

    func testSendKeysRequiresKeys() {
        let (r, ds) = router()
        ds.knownPanes = ["t1"]
        guard case .error(let code, _) = r.handle(method: "pane.send_keys",
                params: ["pane_id": "t1"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    // MARK: - Options

    func testPaneOptions() {
        let (r, ds) = router()
        ds.knownForOptions = ["t1"]
        ds.options["t1"] = [["index": 1, "label": "Yes", "selected": true],
                            ["index": 2, "label": "No", "selected": false]]
        guard case .ok(let d) = r.handle(method: "pane.options", params: ["pane_id": "t1"]),
              let opts = d["options"] as? [[String: Any]] else { return XCTFail() }
        XCTAssertEqual(opts.count, 2)
        XCTAssertEqual(opts[0]["label"] as? String, "Yes")
    }

    func testPaneOptionsUnknownPane() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.options", params: ["pane_id": "nope"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    // MARK: - Zoom

    func testZoomTogglesByDefault() {
        let (r, ds) = router()
        ds.zoomResult = ["zoomed": true]
        guard case .ok(let d) = r.handle(method: "pane.zoom", params: ["pane_id": "t1"]) else { return XCTFail() }
        XCTAssertEqual(d["zoomed"] as? Bool, true)
        XCTAssertEqual(ds.zoomCalls[0].mode, "toggle")
        XCTAssertEqual(ds.zoomCalls[0].pane, "t1")
    }

    func testZoomModeOnAndInvalid() {
        let (r, ds) = router()
        _ = r.handle(method: "pane.zoom", params: ["mode": "on"])
        XCTAssertEqual(ds.zoomCalls[0].mode, "on")
        XCTAssertNil(ds.zoomCalls[0].pane)  // focused
        guard case .error(let code, _) = r.handle(method: "pane.zoom", params: ["mode": "sideways"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testZoomNotFound() {
        let (r, ds) = router()
        ds.zoomResult = nil
        guard case .error(let code, _) = r.handle(method: "pane.zoom", params: ["pane_id": "nope"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    /// A pane that is there but may not zoom (the Browser shows panes as
    /// tabs) says why, not that it is missing.
    func testZoomRefusedByTheLayoutSaysSo() {
        let (r, ds) = router()
        ds.zoomResult = ["refused": "zoom is off while the Browser is shown"]
        guard case .error(let code, let message) = r.handle(method: "pane.zoom", params: ["pane_id": "t1"]) else {
            return XCTFail()
        }
        XCTAssertEqual(code, ControlError.refusedByLayout)
        XCTAssertTrue(message.contains("Browser"))
    }

    // MARK: - Layout

    func testLayoutExport() {
        let (r, ds) = router()
        ds.exportResult = ["root": ["type": "pane"], "worktree_path": "/wt"]
        guard case .ok(let d) = r.handle(method: "layout.export", params: [:]) else { return XCTFail() }
        XCTAssertEqual(d["worktree_path"] as? String, "/wt")
    }

    func testLayoutExportNoActive() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "layout.export", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    func testLayoutApply() {
        let (r, ds) = router()
        let root: [String: Any] = ["type": "pane", "command": "claude"]
        guard case .ok(let d) = r.handle(method: "layout.apply", params: ["root": root]) else { return XCTFail() }
        XCTAssertEqual(d["applied"] as? Bool, true)
        XCTAssertEqual(ds.appliedRoots.count, 1)
    }

    func testLayoutApplyRequiresRoot() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "layout.apply", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testLayoutApplyRejectedByDataSource() {
        let (r, ds) = router()
        ds.applyOk = false
        guard case .error = r.handle(method: "layout.apply", params: ["root": ["type": "pane"]]) else { return XCTFail() }
    }

    // MARK: - Explain

    func testExplainReturnsDetail() {
        let (r, ds) = router()
        ds.explains["t1"] = ["status": "waiting", "decided_by": "screen",
                             "matched_rule": ["id": "permission_prompt"]]
        guard case .ok(let d) = r.handle(method: "pane.explain", params: ["pane_id": "t1"]) else { return XCTFail() }
        XCTAssertEqual(d["status"] as? String, "waiting")
        XCTAssertEqual((d["matched_rule"] as? [String: Any])?["id"] as? String, "permission_prompt")
    }

    func testExplainAliasAndErrors() {
        let (r, ds) = router()
        ds.explains["t1"] = ["status": "idle"]
        guard case .ok = r.handle(method: "agent.explain", params: ["pane_id": "t1"]) else { return XCTFail() }
        guard case .error(let c1, _) = r.handle(method: "pane.explain", params: [:]) else { return XCTFail() }
        XCTAssertEqual(c1, ControlError.invalidParams)
        guard case .error(let c2, _) = r.handle(method: "pane.explain", params: ["pane_id": "nope"]) else { return XCTFail() }
        XCTAssertEqual(c2, ControlError.notFound)
    }

    // MARK: - Split

    func testSplitReturnsNewPaneId() {
        let (r, ds) = router()
        ds.splitResult = "p2"
        guard case .ok(let d) = r.handle(method: "pane.split",
                params: ["pane_id": "t1", "direction": "right", "focus": false]) else { return XCTFail() }
        XCTAssertEqual(d["pane_id"] as? String, "p2")
        XCTAssertEqual(ds.splitCalls.count, 1)
        XCTAssertEqual(ds.splitCalls[0].pane, "t1")
        XCTAssertEqual(ds.splitCalls[0].direction, "right")
        XCTAssertFalse(ds.splitCalls[0].focus)
    }

    func testSplitDefaultsRightAndFocus() {
        let (r, ds) = router()
        _ = r.handle(method: "pane.split", params: [:])
        XCTAssertNil(ds.splitCalls[0].pane)        // nil pane_id → focused
        XCTAssertEqual(ds.splitCalls[0].direction, "right")
        XCTAssertTrue(ds.splitCalls[0].focus)
    }

    func testSplitInvalidDirection() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.split",
                params: ["direction": "sideways"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testSplitUnsplittable() {
        let (r, ds) = router()
        ds.splitResult = nil
        guard case .error(let code, _) = r.handle(method: "pane.split", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    func testCloseAndFocus() {
        let (r, ds) = router()
        guard case .ok(let c) = r.handle(method: "pane.close", params: ["pane_id": "t1"]) else { return XCTFail() }
        XCTAssertEqual(c["closed"] as? Bool, true)
        XCTAssertEqual(ds.closed, ["t1"])
        guard case .ok(let f) = r.handle(method: "pane.focus", params: ["pane_id": "t2"]) else { return XCTFail() }
        XCTAssertEqual(f["focused"] as? Bool, true)
        XCTAssertEqual(ds.focused, ["t2"])
    }

    func testCloseRequiresPaneId() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "pane.close", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
    }

    func testCloseNotFound() {
        let (r, ds) = router()
        ds.mutableOk = false
        guard case .error(let code, _) = r.handle(method: "pane.close", params: ["pane_id": "gone"]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    // MARK: - Wait primitives

    func testWaitForOutputImmediateMatch() {
        let (r, ds) = router()
        ds.reads["t1"] = "build ok\nServer ready on :3000"
        guard case .ok(let d) = r.handle(method: "wait.output",
                params: ["pane_id": "t1", "match": "ready", "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(d["matched"] as? Bool, true)
    }

    func testWaitForOutputTimeout() {
        let (r, ds) = router()
        ds.reads["t1"] = "nothing here"
        guard case .ok(let d) = r.handle(method: "wait.output",
                params: ["pane_id": "t1", "match": "ready", "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(d["matched"] as? Bool, false)
        XCTAssertEqual(d["timed_out"] as? Bool, true)
    }

    func testWaitForOutputRegex() {
        let (r, ds) = router()
        ds.reads["t1"] = "listening on port 8080"
        guard case .ok(let d) = r.handle(method: "wait.output",
                params: ["pane_id": "t1", "match": "port [0-9]+", "regex": true, "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(d["matched"] as? Bool, true)
    }

    func testWaitForOutputUnknownPane() {
        let (r, _) = router()
        guard case .error(let code, _) = r.handle(method: "wait.output",
                params: ["pane_id": "nope", "match": "x", "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    func testWaitAgentStatusMatch() {
        let (r, ds) = router()
        ds.statuses["t1"] = "Waiting"
        guard case .ok(let d) = r.handle(method: "wait.agent_status",
                params: ["pane_id": "t1", "status": "waiting", "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(d["matched"] as? Bool, true)
    }

    func testWaitAgentStatusDoneAliasesIdle() {
        let (r, ds) = router()
        ds.statuses["t1"] = "Idle"
        guard case .ok(let d) = r.handle(method: "wait.agent_status",
                params: ["pane_id": "t1", "status": "done", "timeout_ms": 0]) else { return XCTFail() }
        XCTAssertEqual(d["matched"] as? Bool, true)
    }

    func testControlKeysMapping() {
        XCTAssertEqual(ControlKeys.bytes(for: "esc"), "\u{1b}")
        XCTAssertEqual(ControlKeys.bytes(for: "ctrl+c"), "\u{03}")
        XCTAssertEqual(ControlKeys.bytes(for: "up"), "\u{1b}[A")
        XCTAssertNil(ControlKeys.bytes(for: "enter"))
        XCTAssertTrue(ControlKeys.isEnter("return"))
    }

    func testParseRequest() {
        let req = ControlRouter.parseRequest(#"{"id":"r1","method":"pane.read","params":{"pane_id":"t1"}}"#)
        XCTAssertEqual(req?.id, "r1")
        XCTAssertEqual(req?.method, "pane.read")
        XCTAssertEqual(req?.params["pane_id"] as? String, "t1")
    }

    func testParseRequestMalformed() {
        XCTAssertNil(ControlRouter.parseRequest("not json"))
        XCTAssertNil(ControlRouter.parseRequest(#"{"id":"r1"}"#))  // no method
    }

    func testEncodeResponseRoundTrip() {
        let line = ControlRouter.encodeResponse(id: "r1", result: .ok(["pong": true]))
        XCTAssertTrue(line.hasSuffix("\n"))
        let obj = try! JSONSerialization.jsonObject(with: line.data(using: .utf8)!) as! [String: Any]
        XCTAssertEqual(obj["id"] as? String, "r1")
        XCTAssertEqual((obj["result"] as? [String: Any])?["pong"] as? Bool, true)
    }

    func testEncodeError() {
        let line = ControlRouter.encodeResponse(id: "r2", result: .error(code: -32601, message: "nope"))
        let obj = try! JSONSerialization.jsonObject(with: line.data(using: .utf8)!) as! [String: Any]
        let err = obj["error"] as? [String: Any]
        XCTAssertEqual(err?["code"] as? Int, -32601)
        XCTAssertEqual(err?["message"] as? String, "nope")
    }

    func testPaneSleepByIdAndAll() {
        let (r, ds) = router()
        ds.sleepResult = ["p1", "p2"]
        guard case .ok(let d) = r.handle(method: "pane.sleep", params: ["pane_id": "p1"])
        else { return XCTFail() }
        XCTAssertEqual(d["count"] as? Int, 2)
        XCTAssertEqual(ds.sleepCalls.first ?? nil, "p1")

        _ = r.handle(method: "pane.sleep", params: ["all": true])
        // `all` reaches the data source as nil — "every eligible pane".
        XCTAssertEqual(ds.sleepCalls.count, 2)
        XCTAssertNil(ds.sleepCalls[1])
    }

    /// An empty request must not be read as "sleep everything" — a bare
    /// `pane.sleep` with no target would otherwise blank the whole fleet.
    func testPaneSleepRequiresTarget() {
        let (r, ds) = router()
        guard case .error(let code, _) = r.handle(method: "pane.sleep", params: [:])
        else { return XCTFail() }
        XCTAssertEqual(code, ControlError.invalidParams)
        XCTAssertTrue(ds.sleepCalls.isEmpty)
    }

    func testPaneSleepUnknownPane() {
        let (r, ds) = router()
        ds.sleepResult = nil
        guard case .error(let code, _) = r.handle(method: "pane.sleep", params: ["pane_id": "nope"])
        else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    func testPaneWake() {
        let (r, ds) = router()
        ds.wakeResult = ["p9"]
        guard case .ok(let d) = r.handle(method: "pane.wake", params: ["pane_id": "p9"])
        else { return XCTFail() }
        XCTAssertEqual(d["panes"] as? [String], ["p9"])
        XCTAssertEqual(ds.wakeCalls.first ?? nil, "p9")
    }

    func testAppMemory() {
        let (r, ds) = router()
        ds.memory = ["phys_footprint": 42, "panes_awake": 3]
        guard case .ok(let d) = r.handle(method: "app.memory", params: [:]) else { return XCTFail() }
        XCTAssertEqual(d["panes_awake"] as? Int, 3)

        ds.memory = nil
        guard case .error(let code, _) = r.handle(method: "app.memory", params: [:]) else { return XCTFail() }
        XCTAssertEqual(code, ControlError.notFound)
    }

    // MARK: - Per-pane memory

    private func pane(_ id: String) -> PaneSnapshot {
        PaneSnapshot(paneId: id, worktreePath: "/wt", branch: "b", project: "p",
                     agentType: "claudeCode", status: "Running", lastMessage: "m")
    }

    func testPaneListOmitsMemoryByDefault() {
        // Probing walks the whole process table, so the hot path agents poll
        // must not pay for it unless asked.
        let (r, ds) = router()
        ds.panes = [pane("p1")]
        guard case .ok(let d) = r.handle(method: "pane.list", params: [:]),
              let panes = d["panes"] as? [[String: Any]] else { return XCTFail() }
        XCTAssertEqual(ds.memoryRequests, [false])
        XCTAssertNil(panes.first?["memory_bytes"])
        XCTAssertNil(panes.first?["agent_memory_bytes"])
    }

    func testPaneListRequestsMemoryWhenAsked() {
        let (r, ds) = router()
        ds.panes = [pane("p1")]
        guard case .ok = r.handle(method: "pane.list", params: ["memory": true]) else { return XCTFail() }
        XCTAssertEqual(ds.memoryRequests, [true])
    }

    func testSessionSnapshotHonoursMemoryFlagToo() {
        let (r, ds) = router()
        ds.panes = [pane("p1")]
        guard case .ok = r.handle(method: "session.snapshot", params: ["memory": true]) else { return XCTFail() }
        XCTAssertEqual(ds.memoryRequests, [true])
    }

    func testPaneMemoryIsSerializedInBothBytesAndMB() {
        let (r, ds) = router()
        var p = pane("p1")
        p.memoryBytes = 2 * 1_048_576
        p.agentMemoryBytes = 1_048_576
        p.processName = "claude"
        ds.panes = [p]
        guard case .ok(let d) = r.handle(method: "pane.list", params: ["memory": true]),
              let first = (d["panes"] as? [[String: Any]])?.first else { return XCTFail() }
        XCTAssertEqual(first["memory_bytes"] as? UInt64, 2 * 1_048_576)
        XCTAssertEqual(first["memory_mb"] as? Double, 2.0)
        XCTAssertEqual(first["agent_memory_bytes"] as? UInt64, 1_048_576)
        XCTAssertEqual(first["agent_memory_mb"] as? Double, 1.0)
        XCTAssertEqual(first["process_name"] as? String, "claude")
    }

    func testUnprobedPaneOmitsFieldsRatherThanReportingZero() {
        // "not measured" and "measured as nothing" must stay distinguishable —
        // a zero would read as a pane using no memory.
        let (r, ds) = router()
        ds.panes = [pane("p1")]
        guard case .ok(let d) = r.handle(method: "pane.list", params: ["memory": true]),
              let first = (d["panes"] as? [[String: Any]])?.first else { return XCTFail() }
        XCTAssertNil(first["memory_bytes"])
        XCTAssertNil(first["memory_mb"])
        XCTAssertNil(first["process_name"])
    }
}
