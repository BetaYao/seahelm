import XCTest
import WebKit
@testable import seahelm

/// An `.excalidraw` file opens as a canvas that edits the file itself.
final class CanvasViewTests: XCTestCase {

    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("canvas-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testOnlyExcalidrawFilesAreCanvases() {
        XCTAssertTrue(CanvasFile.isCanvas("/w/design.excalidraw"))
        XCTAssertTrue(CanvasFile.isCanvas("/w/Design.EXCALIDRAW"))
        XCTAssertFalse(CanvasFile.isCanvas("/w/design.excalidraw.png"))
        XCTAssertFalse(CanvasFile.isCanvas("/w/notes.md"))
    }

    func testASaveSaysWhenItIsOnDisk() throws {
        let path = dir.appendingPathComponent("s.excalidraw").path
        let written = expectation(description: "written")
        CanvasFile(path: path).save("{\"a\":1}") {
            XCTAssertEqual(try? String(contentsOfFile: path, encoding: .utf8), "{\"a\":1}")
            written.fulfill()
        }
        wait(for: [written], timeout: 2)
    }

    func testQuittingWaitsForCanvasesAndNotForever() {
        // A canvas whose page has not loaded has nothing to write: done at once.
        let view = CanvasView(path: dir.appendingPathComponent("q.excalidraw").path)
        XCTAssertTrue(CanvasView.anyLive)
        let done = expectation(description: "done")
        CanvasView.flushAll(timeout: 1) { done.fulfill() }
        wait(for: [done], timeout: 2)
        _ = view
    }

    func testAnExcalidrawFileOpensAsACanvasTab() {
        let pane = BrowserPaneView()
        let item = BrowserPaneView.Item.file(path: dir.appendingPathComponent("a.excalidraw").path)
        pane.open(item)
        let content = pane.contentForTesting(item.key)
        XCTAssertNotNil(content.flatMap { find(CanvasView.self, in: $0) })
    }

    func testAMissingFileIsAnEmptyCanvasWrittenOnItsFirstEdit() throws {
        let path = dir.appendingPathComponent("new/board.excalidraw").path
        let file = CanvasFile(path: path)
        XCTAssertEqual(file.load(), "")
        file.save("{\"type\":\"excalidraw\"}")
        try waitForFile(path, toRead: "{\"type\":\"excalidraw\"}")
    }

    func testItsOwnWritesAreNoOutsideChange() throws {
        let path = dir.appendingPathComponent("a.excalidraw").path
        try "{}".write(toFile: path, atomically: true, encoding: .utf8)
        let file = CanvasFile(path: path)
        _ = file.load()
        file.save("{\"v\":1}")
        try waitForFile(path, toRead: "{\"v\":1}")
        XCTAssertFalse(file.changedOnDisk())
    }

    func testAnOutsideWriteIsSeenOnce() throws {
        let path = dir.appendingPathComponent("a.excalidraw").path
        try "{}".write(toFile: path, atomically: true, encoding: .utf8)
        let file = CanvasFile(path: path)
        _ = file.load()
        // A later modification date than the read's, whatever the file system's resolution.
        try "{\"agent\":true}".write(toFile: path, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(5)], ofItemAtPath: path)
        XCTAssertTrue(file.changedOnDisk())
        XCTAssertEqual(file.load(), "{\"agent\":true}")
        XCTAssertFalse(file.changedOnDisk())
    }

    func testATouchThatKeepsTheTextIsNoChange() throws {
        let path = dir.appendingPathComponent("a.excalidraw").path
        try "{}".write(toFile: path, atomically: true, encoding: .utf8)
        let file = CanvasFile(path: path)
        _ = file.load()
        try FileManager.default.setAttributes([.modificationDate: Date().addingTimeInterval(5)], ofItemAtPath: path)
        XCTAssertFalse(file.changedOnDisk())
    }

    func testTheSchemeServesOnlyTheCanvasDirectory() throws {
        let root = dir.appendingPathComponent("canvas")
        try FileManager.default.createDirectory(at: root.appendingPathComponent("assets"), withIntermediateDirectories: true)
        let secret = dir.appendingPathComponent("secret.txt")
        try "x".write(to: secret, atomically: true, encoding: .utf8)

        func resolve(_ s: String) -> String? {
            CanvasSchemeHandler.file(for: URL(string: s)!, root: root)?.lastPathComponent
        }
        XCTAssertEqual(resolve("seahelm-canvas://app/index.html"), "index.html")
        XCTAssertEqual(resolve("seahelm-canvas://app/"), "index.html")
        XCTAssertEqual(resolve("seahelm-canvas://app/assets/index-1.js"), "index-1.js")
        XCTAssertNil(resolve("seahelm-canvas://app/../secret.txt"))
        XCTAssertNil(resolve("seahelm-canvas://app/assets/../../secret.txt"))
        XCTAssertNil(resolve("seahelm-canvas://app/%2E%2E/secret.txt"))
    }

    func testModuleScriptsAndFontsGetTheirTypes() {
        XCTAssertEqual(CanvasSchemeHandler.mimeType(for: URL(fileURLWithPath: "/a/x.js")), "text/javascript")
        XCTAssertEqual(CanvasSchemeHandler.mimeType(for: URL(fileURLWithPath: "/a/x.css")), "text/css")
        XCTAssertEqual(CanvasSchemeHandler.mimeType(for: URL(fileURLWithPath: "/a/x.woff2")), "font/woff2")
    }

    func testLanguageFollowsTheUsersFirstPreference() {
        XCTAssertEqual(CanvasView.langCode(for: "zh-Hans-CN"), "zh-CN")
        XCTAssertEqual(CanvasView.langCode(for: "zh-Hant-TW"), "zh-TW")
        XCTAssertEqual(CanvasView.langCode(for: "ja-JP"), "ja-JP")
        XCTAssertEqual(CanvasView.langCode(for: "en-GB"), "en")
        XCTAssertEqual(CanvasView.langCode(for: "sw"), "en")
    }

    func testOnlyWebAndMailLinksLeaveTheCanvas() {
        XCTAssertNotNil(CanvasView.externalURL("https://example.com/x"))
        XCTAssertNotNil(CanvasView.externalURL("mailto:a@b.c"))
        XCTAssertNil(CanvasView.externalURL("file:///etc/passwd"))
        XCTAssertNil(CanvasView.externalURL("x-app://open"))
        XCTAssertNil(CanvasView.externalURL("javascript:alert(1)"))
    }

    /// The page as bundled: Excalidraw loads from the app's scheme under its
    /// CSP, draws the file it is handed, and an edit comes back as the file.
    func testTheBundledPageDrawsTheFileAndWritesEditsBack() throws {
        let index = Bundle.main.resourceURL!.appendingPathComponent("canvas/index.html")
        let html = try String(contentsOf: index, encoding: .utf8)
        if html.contains("no canvas") { throw XCTSkip("built without npm") }

        let path = dir.appendingPathComponent("board.excalidraw").path
        let scene = """
        {"type":"excalidraw","version":2,"source":"test","elements":[
          {"id":"r1","type":"rectangle","x":10,"y":10,"width":120,"height":60,"angle":0,
           "strokeColor":"#1e1e1e","backgroundColor":"transparent","fillStyle":"solid",
           "strokeWidth":2,"strokeStyle":"solid","roughness":1,"opacity":100,"groupIds":[],
           "frameId":null,"roundness":null,"seed":1,"version":1,"versionNonce":1,
           "isDeleted":false,"boundElements":null,"updated":1,"link":null,"locked":false}
        ],"appState":{},"files":{}}
        """
        try scene.write(toFile: path, atomically: true, encoding: .utf8)

        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 700),
                              styleMask: [.titled], backing: .buffered, defer: false)
        let canvas = CanvasView(path: path)
        canvas.frame = window.contentView!.bounds
        window.contentView!.addSubview(canvas)

        try waitForJS(canvas.webView, "document.querySelectorAll('.excalidraw').length > 0", timeout: 20)
        try waitForJS(canvas.webView,
                      "document.querySelector('.excalidraw') && !!window.seahelmCanvas && seahelmCanvas.flush() !== null")

        canvas.webView.evaluateJavaScript(
            "seahelmCanvas.addSkeleton([{type:'ellipse',x:200,y:10,width:80,height:80}])", completionHandler: nil)
        canvas.flush()
        let deadline = Date().addingTimeInterval(5)
        var elements: [[String: Any]] = []
        while Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            let data = try Data(contentsOf: URL(fileURLWithPath: path))
            let json = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            elements = json?["elements"] as? [[String: Any]] ?? []
            if elements.count == 2 { break }
        }
        XCTAssertEqual(elements.compactMap { $0["type"] as? String }.sorted(), ["ellipse", "rectangle"])
        XCTAssertEqual(elements.first { $0["type"] as? String == "rectangle" }?["id"] as? String, "r1")
    }

    // MARK: Helpers

    private func waitForJS(_ webView: WKWebView, _ condition: String, timeout: TimeInterval = 10) throws {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            var done = false
            var holds = false
            webView.evaluateJavaScript("!!(\(condition))") { result, _ in
                holds = (result as? Bool) == true
                done = true
            }
            while !done { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
            if holds { return }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        }
        XCTFail("page never satisfied: \(condition)")
        throw XCTSkip("page did not load")
    }

    private func waitForFile(_ path: String, toRead expected: String, timeout: TimeInterval = 2) throws {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if (try? String(contentsOfFile: path, encoding: .utf8)) == expected { return }
            RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        }
        XCTFail("\(path) never read \(expected)")
    }

    private func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let hit = view as? T { return hit }
        for sub in view.subviews {
            if let hit = find(type, in: sub) { return hit }
        }
        return nil
    }
}
