import XCTest
@testable import seahelm

/// A worktree's Browser tabs across launches: what is kept, how it reads
/// back, and what is let go.
final class BrowserTabStoreTests: XCTestCase {

    private var dir: URL!

    override func setUp() {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("browser-tabs-\(UUID().uuidString)")
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: dir)
    }

    private var file: URL { dir.appendingPathComponent("browser-tabs.json") }

    func testEveryKindOfItemRoundTrips() {
        let items: [BrowserPaneView.Item] = [
            .file(path: "/w/a.swift"),
            .change(worktreePath: "/w", path: "b.swift"),
            .web(URL(string: "http://localhost:3000/x")!),
            .pullRequests(owner: "o", repo: "r"),
            .pullRequest(owner: "o", repo: "r", number: 9),
        ]
        for item in items {
            let back = BrowserTabRecord(item).item
            if let url = item.webURL {
                XCTAssertEqual(back?.webURL, url, "a page comes back as a fresh tab on the same address")
            } else {
                XCTAssertEqual(back, item)
            }
        }
    }

    func testAnUnknownKindIsSkippedNotAnError() throws {
        // Keyed by a directory that exists: the store forgets missing ones.
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let json = #"{"\#(dir.path)":{"tabs":[{"kind":"hologram"},{"kind":"file","path":"/w/a"}],"active":1,"recent":[]}}"#
        try Data(json.utf8).write(to: file)
        let store = BrowserTabStore(fileURL: file)
        let pane = BrowserPaneView()
        pane.restore(try XCTUnwrap(store.state(for: dir.path)))
        XCTAssertEqual(pane.itemsForTesting, [.file(path: "/w/a")])
    }

    func testWritesAreReadByTheNextLaunch() {
        let state = BrowserTabsState(tabs: [BrowserTabRecord(.file(path: "/w/a"))], active: 0, recent: [])
        let store = BrowserTabStore(fileURL: file, delay: 0)
        store.set(state, for: dir.path)
        store.flush()
        XCTAssertEqual(BrowserTabStore(fileURL: file).state(for: dir.path), state)
    }

    func testAnEmptyBrowserKeepsNoEntry() {
        let store = BrowserTabStore(fileURL: nil)
        store.set(BrowserTabsState(tabs: [BrowserTabRecord(.file(path: "/a"))], active: 0, recent: []), for: "/w")
        store.set(BrowserTabsState(tabs: [], active: nil, recent: []), for: "/w")
        XCTAssertNil(store.state(for: "/w"))
    }

    func testOnlyWorktreesGoneFromAMountedDiskAreForgotten() {
        let store = BrowserTabStore(fileURL: nil)
        let state = BrowserTabsState(tabs: [BrowserTabRecord(.file(path: "/a"))], active: 0, recent: [])
        store.set(state, for: "/repos/kept")
        store.set(state, for: "/repos/removed")
        store.set(state, for: "/Volumes/gone/repo")
        let present: Set<String> = ["/repos", "/repos/kept", "/Volumes"]
        store.pruneMissing(exists: { present.contains($0) })
        XCTAssertNotNil(store.state(for: "/repos/kept"))
        XCTAssertNil(store.state(for: "/repos/removed"))
        XCTAssertNotNil(store.state(for: "/Volumes/gone/repo"), "an unmounted volume loses nothing")
    }

    func testGoneMeansMissingUnderAParentThatIsThere() {
        let present: Set<String> = ["/repos", "/repos/kept"]
        let exists: (String) -> Bool = { present.contains($0) }
        XCTAssertFalse(BrowserTabStore.isGone("/repos/kept", exists: exists))
        XCTAssertTrue(BrowserTabStore.isGone("/repos/removed", exists: exists))
        XCTAssertFalse(BrowserTabStore.isGone("/Volumes/dropped/repo", exists: exists))
    }

    // MARK: The pane's side

    func testBlankTabsAreNotKeptAndTheActiveOneIsByPosition() {
        let pane = BrowserPaneView()
        let a = BrowserPaneView.Item.file(path: "/w/a")
        let b = BrowserPaneView.Item.change(worktreePath: "/w", path: "b")
        pane.open(a)
        pane.openBlankWebTab()
        pane.open(b)
        let state = pane.persistedState
        XCTAssertEqual(state.tabs.compactMap(\.item), [a, b])
        XCTAssertEqual(state.active, 1)
        XCTAssertEqual(state.recent.compactMap(\.item), [b, a])
    }

    func testRestoringBuildsOnlyTheTabOnShow() {
        let a = BrowserPaneView.Item.file(path: "/w/a")
        let b = BrowserPaneView.Item.change(worktreePath: "/w", path: "b")
        let c = BrowserPaneView.Item.pullRequests(owner: "o", repo: "r")
        let state = BrowserTabsState(tabs: [a, b, c].map(BrowserTabRecord.init), active: 1,
                                     recent: [BrowserTabRecord(a)])
        let pane = BrowserPaneView()
        pane.restore(state)
        XCTAssertEqual(pane.itemsForTesting, [a, b, c])
        XCTAssertEqual(pane.activeItemForTesting, b)
        XCTAssertEqual(pane.recent, [a])
        XCTAssertEqual(pane.builtTabCountForTesting, 1)
        XCTAssertNotNil(pane.contentForTesting(b.key))

        pane.select(c.key)
        XCTAssertEqual(pane.builtTabCountForTesting, 2, "a tab is built the first time it is shown")
        XCTAssertNil(pane.contentForTesting(a.key))
    }

    func testAnActiveIndexOutOfRangeFallsBackToTheLastTab() {
        let a = BrowserPaneView.Item.file(path: "/w/a")
        let b = BrowserPaneView.Item.file(path: "/w/b")
        let pane = BrowserPaneView()
        pane.restore(BrowserTabsState(tabs: [a, b].map(BrowserTabRecord.init), active: 7, recent: []))
        XCTAssertEqual(pane.activeItemForTesting, b)
    }
}
