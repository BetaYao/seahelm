import XCTest
import AppKit
@testable import seahelm

final class FileTreeOutlineControllerTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("seahelm-filetree-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent("Sources/App", isDirectory: true),
            withIntermediateDirectories: true
        )
        try Data().write(to: root.appendingPathComponent("Sources/App/Main.swift"))
        try Data().write(to: root.appendingPathComponent(".env"))
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent(".config", isDirectory: true),
            withIntermediateDirectories: true
        )
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
        root = nil
    }

    func testChildNodesHideDotfilesByDefault() {
        let nodes = FileTreeOutlineController.childNodes(of: root, showHidden: false)
        let names = nodes.map(\.url.lastPathComponent)
        XCTAssertEqual(names, ["Sources"])
    }

    func testChildNodesIncludeDotfilesWhenShowHidden() {
        let nodes = FileTreeOutlineController.childNodes(of: root, showHidden: true)
        let names = Set(nodes.map(\.url.lastPathComponent))
        XCTAssertEqual(names, ["Sources", ".config", ".env"])
    }

    func testInitialRootNodesAreVisibleWithoutAnotherRefresh() {
        let nodes = FileTreeOutlineController.childNodes(of: root)
        let controller = FileTreeOutlineController(rootPath: root.path, initialRootNodes: nodes)
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 280, height: 400))
        scroll.documentView = controller.outlineView
        controller.outlineView.frame = scroll.bounds

        XCTAssertGreaterThan(controller.outlineView.numberOfRows, 0)
    }

    /// Spins the main run loop until `condition` holds: listings land there.
    private func waitUntil(_ timeout: TimeInterval = 5, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        return condition()
    }

    private func mounted(_ controller: FileTreeOutlineController) -> FileTreeOutlineController {
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 280, height: 400))
        scroll.documentView = controller.outlineView
        controller.outlineView.frame = scroll.bounds
        return controller
    }

    private func rowNames(_ controller: FileTreeOutlineController) -> [String] {
        (0..<controller.outlineView.numberOfRows).compactMap {
            (controller.outlineView.item(atRow: $0) as? FileTreeNode)?.url.lastPathComponent
        }
    }

    /// The root is listed off the main thread; its rows arrive by themselves.
    func testRootIsListedInTheBackground() {
        let controller = mounted(FileTreeOutlineController(rootPath: root.path))
        XCTAssertTrue(waitUntil { self.rowNames(controller) == ["Sources"] })
    }

    /// Opening a folder never lists it on the main thread: it opens empty and
    /// its rows go in when the listing lands.
    func testExpandingAFolderListsItInTheBackground() throws {
        let controller = mounted(FileTreeOutlineController(rootPath: root.path))
        XCTAssertTrue(waitUntil { controller.outlineView.numberOfRows == 1 })
        let sources = try XCTUnwrap(controller.outlineView.item(atRow: 0) as? FileTreeNode)
        controller.outlineView.expandItem(sources)
        try XCTSkipIf(!controller.outlineView.isItemExpanded(sources), "NSOutlineView did not expand in this host")
        XCTAssertTrue(waitUntil { self.rowNames(controller) == ["Sources", "App"] })
    }

    /// Refresh lists again what was listed, swaps it in, and keeps the
    /// folders that were open open — the same node objects, not a rebuilt tree.
    func testRefreshKeepsOpenFoldersAndPicksUpNewFiles() throws {
        let controller = mounted(FileTreeOutlineController(rootPath: root.path))
        XCTAssertTrue(waitUntil { controller.outlineView.numberOfRows == 1 })
        let sources = root.appendingPathComponent("Sources").standardizedFileURL.path
        let app = root.appendingPathComponent("Sources/App").standardizedFileURL.path
        controller.restoreExpansion([sources, app])
        try XCTSkipIf(!waitUntil { controller.currentExpandedPaths() == [sources, app] },
                      "NSOutlineView did not expand in this host")
        let node = controller.outlineView.item(atRow: 0) as? FileTreeNode

        try Data().write(to: root.appendingPathComponent("Sources/App/New.swift"))
        controller.perform(NSSelectorFromString("refreshAction"))

        XCTAssertTrue(waitUntil { self.rowNames(controller).contains("New.swift") })
        XCTAssertEqual(rowNames(controller), ["Sources", "App", "Main.swift", "New.swift"])
        XCTAssertEqual(controller.currentExpandedPaths(), [sources, app])
        XCTAssertTrue(controller.outlineView.item(atRow: 0) as? FileTreeNode === node)
    }

    func testMergeKeepsNodesStillThere() {
        let dir = FileTreeNode(url: root.appendingPathComponent("Sources"), isDirectory: true)
        dir.children = []
        let gone = FileTreeNode(url: root.appendingPathComponent("gone.txt"), isDirectory: false)
        let fresh = [
            FileTreeNode(url: root.appendingPathComponent("Sources"), isDirectory: true),
            FileTreeNode(url: root.appendingPathComponent("new.txt"), isDirectory: false),
        ]
        let merged = FileTreeOutlineController.merge([dir, gone], fresh)
        XCTAssertTrue(merged[0] === dir, "a folder still there keeps its node and its listing")
        XCTAssertTrue(merged[1] === fresh[1])
        XCTAssertEqual(merged.count, 2)
    }

    /// Toggling showHidden rebuilds the tree — previously this dropped expansion
    /// because `didSet` called bare `reload()`. Drive the outline through a
    /// scroll view and assert folders stay open across the toggle.
    func testTogglingShowHiddenPreservesExpandedFolders() throws {
        let controller = mounted(FileTreeOutlineController(rootPath: root.path))
        XCTAssertTrue(waitUntil { controller.outlineView.numberOfRows > 0 })

        let sources = root.appendingPathComponent("Sources").standardizedFileURL.path
        let app = root.appendingPathComponent("Sources/App").standardizedFileURL.path
        controller.restoreExpansion([sources, app])
        try XCTSkipIf(!waitUntil { controller.currentExpandedPaths() == [sources, app] },
                      "NSOutlineView did not expand in this host")
        let before = controller.currentExpandedPaths()

        controller.showHidden.toggle()
        XCTAssertTrue(waitUntil { self.rowNames(controller).contains(".env") })

        XCTAssertEqual(
            controller.currentExpandedPaths(),
            before,
            "showHidden toggle must restore the pre-toggle expansion snapshot"
        )
        XCTAssertTrue(before.isSuperset(of: [sources, app]))
    }

    func testRestoreExpansionStopsWhenPathsAreMissing() {
        let controller = FileTreeOutlineController(rootPath: root.path)
        // Must terminate even when nothing in the outline matches.
        controller.restoreExpansion(["/definitely/not/in/this/tree"])
        XCTAssertEqual(controller.currentExpandedPaths(), [])
    }

    // MARK: - Watcher filtering

    /// The tree reloads a directory as a unit, so the stream asks for directory
    /// granularity and drops batches that only touch build output. A worktree
    /// being built in produces tens of thousands of such events, all of which
    /// fseventsd has to record and deliver.
    func testWatcherIgnoresBuildAndGitChurn() {
        XCTAssertFalse(DirectoryWatcher.hasRelevantChange(in: [
            "/wt/.git/index",
            "/wt/node_modules/foo/package.json",
            "/wt/.build/Debug/thing.o",
            "/wt/DerivedData/Build/x",
        ]))
    }

    func testWatcherReportsRealChanges() {
        XCTAssertTrue(DirectoryWatcher.hasRelevantChange(in: ["/wt/Sources/App.swift"]))
    }

    /// One real edit inside a noisy batch must still redraw — the filter drops
    /// batches, not paths.
    func testWatcherReportsMixedBatch() {
        XCTAssertTrue(DirectoryWatcher.hasRelevantChange(in: [
            "/wt/node_modules/a", "/wt/README.md", "/wt/.git/HEAD",
        ]))
    }

    /// The directory itself, not just paths beneath it.
    func testWatcherIgnoresTheDirectoryEntryItself() {
        XCTAssertFalse(DirectoryWatcher.hasRelevantChange(in: ["/wt/node_modules"]))
    }

    /// A name that merely contains an ignored word is a normal file.
    func testWatcherDoesNotIgnoreLookalikeNames() {
        XCTAssertTrue(DirectoryWatcher.hasRelevantChange(in: ["/wt/Sources/node_modules_helper.swift"]))
        XCTAssertTrue(DirectoryWatcher.hasRelevantChange(in: ["/wt/my.build.log"]))
    }
}
