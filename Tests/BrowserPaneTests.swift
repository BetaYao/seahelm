import XCTest
@testable import seahelm

/// A worktree's Browser: tabs of files and changes, opened right of the tab on
/// screen, reused when open already, and an empty page — not a hidden column —
/// once the last one closes.
final class BrowserPaneTests: XCTestCase {

    private let a = BrowserPaneView.Item.change(worktreePath: "/w", path: "a.swift")
    private let b = BrowserPaneView.Item.change(worktreePath: "/w", path: "b.swift")
    private let c = BrowserPaneView.Item.change(worktreePath: "/w", path: "c.swift")

    func testReopeningSelectsInsteadOfDuplicating() {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b); pane.open(c)
        pane.open(a)
        XCTAssertEqual(pane.itemsForTesting, [a, b, c])
        XCTAssertEqual(pane.activeItemForTesting, a)
        XCTAssertEqual(pane.title, "Δ a.swift")
    }

    func testNewTabsOpenRightOfTheOneOnScreen() {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b)
        pane.select(a.key)
        pane.open(c)
        XCTAssertEqual(pane.itemsForTesting, [a, c, b])
        XCTAssertEqual(pane.activeItemForTesting, c)
    }

    func testClosingLeavesTheLeftNeighbourAndFinallyTheEmptyPage() {
        let pane = BrowserPaneView()
        var changes = 0
        var lastClosed = 0
        pane.onTabsChange = { changes += 1 }
        pane.onLastTabClosed = { lastClosed += 1 }
        pane.open(a); pane.open(b); pane.open(c)
        XCTAssertFalse(pane.showsEmptyPageForTesting)

        pane.close(c.key)
        XCTAssertEqual(pane.activeItemForTesting, b, "closing the active tab shows its left neighbour")
        pane.close(a.key)
        XCTAssertEqual(pane.activeItemForTesting, b, "closing another keeps the active one")
        XCTAssertEqual(lastClosed, 0, "tabs remain: the Browser stays")
        pane.closeActive()
        XCTAssertTrue(pane.isEmpty)
        XCTAssertNil(pane.activeKey)
        XCTAssertTrue(pane.showsEmptyPageForTesting, "shown again, it opens on the empty page")
        XCTAssertEqual(lastClosed, 1, "the last tab closed asks to hide the Browser")
        XCTAssertGreaterThan(changes, 0)
    }

    func testEmptyPageOffersRecentItemsMostRecentFirst() {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b); pane.open(a)
        XCTAssertEqual(pane.recent, [a, b])
        pane.closeActive(); pane.closeActive()
        XCTAssertEqual(pane.recent, [a, b], "closing a tab keeps it in recent")
    }

    func testRecentIsCapped() {
        let pane = BrowserPaneView()
        for i in 0..<(BrowserPaneView.recentLimit + 3) {
            pane.open(.change(worktreePath: "/w", path: "f\(i).swift"))
        }
        XCTAssertEqual(pane.recent.count, BrowserPaneView.recentLimit)
        XCTAssertEqual(pane.recent.first, .change(worktreePath: "/w", path: "f12.swift"))
    }

    func testStripItemsFollowTheTabs() {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b)
        XCTAssertEqual(pane.stripItems.map(\.id), [a.key, b.key])
        XCTAssertTrue(pane.stripItems.allSatisfy(\.closable))
        XCTAssertEqual(pane.activeKey, b.key)
    }

    func testFileAndChangeOfOnePathAreTwoTabs() {
        XCTAssertNotEqual(BrowserPaneView.Item.file(path: "/w/a.swift").key,
                          BrowserPaneView.Item.change(worktreePath: "/w", path: "/w/a.swift").key)
        XCTAssertEqual(BrowserPaneView.Item.file(path: "/w/src/a.swift").title, "a.swift")
    }

    /// The split tree holds terminals only now; what it used to hold beside
    /// them opens in the Browser.
    func testSplitTreeHoldsTerminalsOnly() {
        let t = SplitTree(worktreePath: "/w", rootLeafId: "t1", stationId: "s1", paneSessionKey: "seahelm-w")
        t.splitFocusedLeaf(axis: .horizontal, newLeafId: "t2", newStationId: "s2", newSessionName: "seahelm-w--pane-1")
        XCTAssertEqual(t.paneIds, t.allLeaves.map(\.id))
        XCTAssertEqual(t.leafCount, 2)
        XCTAssertEqual(t.toCodable().paneSessionKeys, ["seahelm-w", "seahelm-w--pane-1"])
    }

    // MARK: Web tabs

    func testAPageAlreadyOnShowIsReusedNotDuplicated() {
        let pane = BrowserPaneView()
        pane.open(.web(URL(string: "http://localhost:3000")!))
        pane.open(a)
        pane.open(.web(URL(string: "http://localhost:3000/")!))
        XCTAssertEqual(pane.itemsForTesting.count, 2)
        XCTAssertEqual(pane.activeItemForTesting?.webURL?.absoluteString, "http://localhost:3000")
        XCTAssertEqual(pane.title, "localhost:3000")
        XCTAssertEqual(pane.recent.count, 2, "one page, one recent entry")
    }

    func testANewTabIsTheStartPage() {
        let pane = BrowserPaneView()
        pane.openNewTab()
        let key = try! XCTUnwrap(pane.activeKey)
        XCTAssertTrue(key.hasPrefix("start:"))
        XCTAssertEqual(pane.title, "New Tab")
        XCTAssertTrue(pane.contentForTesting(key) is BrowserEmptyView, "the same page as no tab at all")
        XCTAssertTrue(pane.recent.isEmpty, "a new tab is nothing to reopen")

        pane.openNewTab()
        XCTAssertEqual(pane.itemsForTesting.count, 2, "each + is a tab of its own")
    }

    func testAnAddressTypedInANewTabTakesItsPlace() throws {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b)
        pane.select(a.key)
        pane.openNewTab()
        let page = try XCTUnwrap(pane.contentForTesting(XCTUnwrap(pane.activeKey)) as? BrowserEmptyView)
        page.onSubmitAddress?("localhost:5173")
        XCTAssertEqual(pane.itemsForTesting.count, 3, "no tab left over")
        XCTAssertEqual(pane.itemsForTesting[1].webURL?.absoluteString, "http://localhost:5173", "where the new tab was")
        XCTAssertEqual(pane.activeItemForTesting, pane.itemsForTesting[1])
    }

    func testARecentItemPickedInANewTabTakesItsPlaceOrIsSelected() throws {
        let pane = BrowserPaneView()
        pane.open(a); pane.open(b)
        pane.close(a.key)
        pane.openNewTab()
        var page = try XCTUnwrap(pane.contentForTesting(XCTUnwrap(pane.activeKey)) as? BrowserEmptyView)
        page.onPick?(a.key)
        XCTAssertEqual(pane.itemsForTesting, [b, a])

        pane.openNewTab()
        page = try XCTUnwrap(pane.contentForTesting(XCTUnwrap(pane.activeKey)) as? BrowserEmptyView)
        page.onPick?(b.key)
        XCTAssertEqual(pane.itemsForTesting, [b, a], "an open item is selected, the new tab goes")
        XCTAssertEqual(pane.activeItemForTesting, b)
    }

    func testNewCanvasMakesAFileAtTheTopOfTheWorktreeInTheNewTabsPlace() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("wt-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let pane = BrowserPaneView()
        pane.worktreePath = dir.path
        pane.openNewTab()
        let page = try XCTUnwrap(pane.contentForTesting(XCTUnwrap(pane.activeKey)) as? BrowserEmptyView)
        page.clickNewCanvasForTesting()

        let path = dir.appendingPathComponent("untitled.excalidraw").path
        XCTAssertEqual(pane.itemsForTesting, [.file(path: path)])
        XCTAssertEqual(try String(contentsOfFile: path, encoding: .utf8), CanvasFile.emptyScene)

        pane.newCanvas(replacing: nil)
        XCTAssertEqual(pane.activeItemForTesting, .file(path: dir.appendingPathComponent("untitled-2.excalidraw").path),
                       "never over an existing file")
    }

    func testNoWorktreeNoCanvas() {
        let pane = BrowserPaneView()
        XCTAssertNil(pane.newCanvas(replacing: nil))
        XCTAssertTrue(pane.isEmpty)
    }

    func testRecentItemsAreMarkedByKind() {
        XCTAssertEqual(BrowserPaneView.Item.file(path: "/w/a.excalidraw").symbol, "scribble.variable")
        XCTAssertEqual(BrowserPaneView.Item.file(path: "/w/a.swift").symbol, "doc.text")
        XCTAssertEqual(BrowserPaneView.Item.web(URL(string: "http://localhost")!).symbol, "globe")
    }

    func testTypingAnAddressOnTheEmptyPageOpensAWebTab() {
        let pane = BrowserPaneView()
        pane.submitAddressForTesting("localhost:5173")
        XCTAssertEqual(pane.activeItemForTesting?.webURL?.absoluteString, "http://localhost:5173")
    }

    func testARecentPageReopensInATabOfItsOwn() {
        let pane = BrowserPaneView()
        let page = URL(string: "http://127.0.0.1:8000/docs")!
        pane.open(.web(page))
        pane.closeActive()
        XCTAssertTrue(pane.isEmpty)
        pane.pickRecentForTesting("url:" + BrowserPaneView.Item.pageKey(page))
        XCTAssertEqual(pane.activeItemForTesting?.webURL, page)
    }

    // MARK: Pull requests

    func testAPullRequestIsATabOfItsOwnAndReusedWhenOpenedAgain() {
        let pane = BrowserPaneView()
        let pr = BrowserPaneView.Item.pullRequest(owner: "o", repo: "r", number: 12)
        pane.open(pr); pane.open(a); pane.open(pr)
        XCTAssertEqual(pane.itemsForTesting, [pr, a])
        XCTAssertEqual(pane.activeItemForTesting, pr)
        XCTAssertEqual(pane.title, "PR #12")
        XCTAssertEqual(pr.key, "pr:o/r#12")
        XCTAssertEqual(BrowserPaneView.Item.pullRequests(owner: "o", repo: "r").title, "Pull Requests")
    }

    func testWithoutATokenAPullRequestTabSaysSo() {
        let pane = BrowserPaneView()
        pane.prService = { _, _ in nil }
        let pr = BrowserPaneView.Item.pullRequest(owner: "o", repo: "r", number: 1)
        pane.open(pr)
        let content = try! XCTUnwrap(pane.contentForTesting(pr.key))
        XCTAssertNil(Self.find(PRDiffView.self, in: content))
        XCTAssertTrue(Self.labels(in: content).contains { $0.contains("No GitHub token") })
    }

    func testWithATokenAPullRequestTabShowsThePR() {
        let pane = BrowserPaneView()
        pane.prService = { owner, repo in GitHubPRService(token: "t", owner: owner, repo: repo, requestTimeout: 0.01) }
        let pr = BrowserPaneView.Item.pullRequest(owner: "o", repo: "r", number: 7)
        pane.open(pr)
        XCTAssertNotNil(Self.find(PRDiffView.self, in: try! XCTUnwrap(pane.contentForTesting(pr.key))))
    }

    /// A list tab built before there was a token is built again on reopen.
    func testAPullRequestListIsBuiltAgainWhenReopened() {
        let pane = BrowserPaneView()
        var token: String?
        pane.prService = { owner, repo in
            token.map { GitHubPRService(token: $0, owner: owner, repo: repo, requestTimeout: 0.01) }
        }
        let list = BrowserPaneView.Item.pullRequests(owner: "o", repo: "r")
        pane.open(list)
        XCTAssertNil(Self.find(PRListView.self, in: pane.contentForTesting(list.key)!))
        token = "t"
        pane.open(list)
        XCTAssertNotNil(Self.find(PRListView.self, in: pane.contentForTesting(list.key)!))
        XCTAssertEqual(pane.itemsForTesting, [list])
    }

    /// A page printed as 0.0.0.0 is the tab already showing it on 127.0.0.1.
    func testAZeroAddressPageIsTheLoopbackTab() {
        let pane = BrowserPaneView()
        pane.open(.web(URL(string: "http://127.0.0.1:8000/")!))
        pane.open(.web(URL(string: "http://0.0.0.0:8000")!))
        XCTAssertEqual(pane.itemsForTesting.count, 1)
    }

    /// Opening a file in a window: the keyboard the spinner took is passed on
    /// to the editor once the file has loaded — to its text view, or, while
    /// that is not built yet (it builds once on screen), held for it. The
    /// window stays off screen: an on-screen editor outlives the test and
    /// starves the run loop of later ones.
    func testTheEditorIsHandedTheKeyboardOnceTheFileHasLoaded() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("browser-focus-\(UUID().uuidString).txt")
        try "hello\n".write(to: file, atomically: true, encoding: .utf8)
        defer { try? FileManager.default.removeItem(at: file) }

        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 600),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let pane = BrowserPaneView()
        pane.frame = window.contentView!.bounds
        window.contentView!.addSubview(pane)
        defer { pane.removeFromSuperview(); window.close() }

        let item = BrowserPaneView.Item.file(path: file.path)
        pane.open(item)
        pane.focusContent()
        XCTAssertTrue(window.firstResponder is CenterOverlayView, "the spinner holds the keyboard meanwhile")

        var editor: CodeEditorView?
        let deadline = Date().addingTimeInterval(10)
        while editor == nil, Date() < deadline {
            RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.02))
            editor = pane.contentForTesting(item.key).flatMap { Self.find(CodeEditorView.self, in: $0) }
        }
        let loaded = try XCTUnwrap(editor)
        XCTAssertTrue(loaded.wantsKeyboardForTesting || window.firstResponder.map { r in
            (r as? NSView)?.isDescendant(of: loaded) == true } == true,
            "the editor was not handed the keyboard")
    }

    /// The list is a tab of the same Browser, reached from the PR on show.
    func testAllPullRequestsOpensTheListBesideThePR() {
        let pane = BrowserPaneView()
        pane.prService = { owner, repo in GitHubPRService(token: "t", owner: owner, repo: repo, requestTimeout: 0.01) }
        let pr = BrowserPaneView.Item.pullRequest(owner: "o", repo: "r", number: 7)
        pane.open(pr)
        let view = try! XCTUnwrap(Self.find(PRDiffView.self, in: try! XCTUnwrap(pane.contentForTesting(pr.key))))
        view.onShowList?()
        XCTAssertEqual(pane.itemsForTesting, [pr, .pullRequests(owner: "o", repo: "r")])
        XCTAssertEqual(pane.activeItemForTesting, .pullRequests(owner: "o", repo: "r"))
        XCTAssertNotNil(Self.find(PRListView.self, in: try! XCTUnwrap(pane.contentForTesting("prs:o/r"))))
    }

    /// Closing a PR tab lets its view (and its requests) go.
    func testClosingAPullRequestTabReleasesIt() {
        let pane = BrowserPaneView()
        pane.prService = { owner, repo in GitHubPRService(token: "t", owner: owner, repo: repo, requestTimeout: 0.01) }
        let pr = BrowserPaneView.Item.pullRequest(owner: "o", repo: "r", number: 7)
        weak var weakView: PRDiffView?
        autoreleasepool {
            pane.open(pr)
            weakView = Self.find(PRDiffView.self, in: pane.contentForTesting(pr.key)!)
            pane.close(pr.key)
        }
        let deadline = Date().addingTimeInterval(15)
        while weakView != nil, Date() < deadline {
            autoreleasepool { RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.02)) }
        }
        XCTAssertNil(weakView, "a closed PR tab must not linger")
    }

    private static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let hit = view as? T { return hit }
        for sub in view.subviews { if let hit = find(type, in: sub) { return hit } }
        return nil
    }

    private static func labels(in view: NSView) -> [String] {
        ((view as? NSTextField).map { [$0.stringValue] } ?? []) + view.subviews.flatMap { labels(in: $0) }
    }
}
