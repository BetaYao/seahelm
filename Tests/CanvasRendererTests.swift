import XCTest
@testable import seahelm

/// What `seahelm canvas add` and `png` run on: the canvas page with nothing
/// on screen, adding to a file and drawing it.
final class CanvasRendererTests: XCTestCase {

    private var dir: URL!

    override func setUpWithError() throws {
        let index = Bundle.main.resourceURL!.appendingPathComponent("canvas/index.html")
        if (try? String(contentsOf: index, encoding: .utf8))?.contains("no canvas") != false {
            throw XCTSkip("built without the canvas page")
        }
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("render-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let dir { try? FileManager.default.removeItem(at: dir) }
    }

    func testMermaidMakesANewCanvasAndSkeletonsGoBelowIt() throws {
        let path = dir.appendingPathComponent("flow.excalidraw").path
        let first = try wait { done in
            CanvasRenderer.shared.add(.mermaid("flowchart LR\n  A[Client] --> B[API] --> C[(DB)]"), to: path, completion: done)
        }
        XCTAssertGreaterThan(first, 3, "three nodes and two arrows at least")
        let before = try elements(path)
        XCTAssertTrue(before.contains { ($0["text"] as? String) == "API" })
        let bottom = before.map { ($0["y"] as! Double) + ($0["height"] as! Double) }.max()!

        let skeleton: [Any] = [["type": "rectangle", "x": 0, "y": 0, "width": 160, "height": 60,
                                "label": ["text": "Cache"]]]
        let second = try wait { done in CanvasRenderer.shared.add(.elements(skeleton), to: path, completion: done) }
        XCTAssertEqual(second, 2, "the box and its label")
        let after = try elements(path)
        XCTAssertEqual(after.count, before.count + 2)
        let box = try XCTUnwrap(after.first { ($0["type"] as? String) == "rectangle" && !before.map { $0["id"] as! String }.contains($0["id"] as! String) })
        XCTAssertGreaterThan(box["y"] as! Double, bottom, "added below what was there")
    }

    /// The two examples the `seahelm` skill gives, as written there.
    func testTheSkillsExamplesWork() throws {
        let path = dir.appendingPathComponent("plan.excalidraw").path
        let skeleton = """
        [{"type":"rectangle","id":"a","x":0,"y":0,"width":180,"height":70,"label":{"text":"Now"}},
         {"type":"rectangle","id":"b","x":320,"y":0,"width":180,"height":70,"label":{"text":"Next"}},
         {"type":"arrow","x":180,"y":35,"width":140,"height":0,"start":{"id":"a"},"end":{"id":"b"}}]
        """
        let parsed = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(skeleton.utf8)) as? [Any])
        _ = try wait { done in CanvasRenderer.shared.add(.elements(parsed), to: path, completion: done) }
        var all = try elements(path)
        let arrow = try XCTUnwrap(all.first { ($0["type"] as? String) == "arrow" })
        let boxes = all.filter { ($0["type"] as? String) == "rectangle" }.map { $0["id"] as! String }
        XCTAssertEqual(Set([(arrow["startBinding"] as? [String: Any])?["elementId"] as? String,
                            (arrow["endBinding"] as? [String: Any])?["elementId"] as? String].compactMap { $0 }),
                       Set(boxes), "the arrow is bound to both boxes")

        _ = try wait { done in
            CanvasRenderer.shared.add(.mermaid("flowchart LR\n  A[Client] -->|HTTPS| B[API] --> C[(Postgres)]"),
                                      to: path, completion: done)
        }
        all = try elements(path)
        let words = all.compactMap { $0["text"] as? String }
        for word in ["Now", "Next", "Client", "HTTPS", "API", "Postgres"] {
            XCTAssertTrue(words.contains(word), "\(word) in \(words)")
        }
    }

    /// Labels are measured in the font they are drawn in, so a word fits its
    /// box: no "Y / ou" in a small circle, no line running out of a box.
    func testMermaidLabelsFitTheirShapesInTheDrawnFont() throws {
        let path = dir.appendingPathComponent("fit.excalidraw").path
        _ = try wait { done in
            CanvasRenderer.shared.add(.mermaid("flowchart LR\n  U((You)) --> R[CanvasRenderer: hidden page]"),
                                      to: path, completion: done)
        }
        let all = try elements(path)
        let you = try XCTUnwrap(all.first { ($0["originalText"] as? String) == "You" })
        XCTAssertEqual(you["text"] as? String, "You", "the word is not broken")
        for text in all where text["containerId"] is String {
            let box = try XCTUnwrap(all.first { $0["id"] as? String == text["containerId"] as? String })
            XCTAssertLessThanOrEqual(text["width"] as! Double, box["width"] as! Double,
                                     "\(text["text"] ?? "") fits inside its \(box["type"] ?? "")")
        }
    }

    func testAPNGOfTheCanvas() throws {
        let path = dir.appendingPathComponent("a.excalidraw").path
        _ = try wait { done in
            CanvasRenderer.shared.add(.elements([["type": "ellipse", "x": 0, "y": 0, "width": 100, "height": 100]]),
                                      to: path, completion: done)
        }
        let data = try wait { done in CanvasRenderer.shared.png(of: path, scale: 1, dark: false, completion: done) }
        XCTAssertEqual(Array(data.prefix(4)), [0x89, 0x50, 0x4E, 0x47], "a PNG")
        XCTAssertNotNil(NSImage(data: data))
    }

    func testBadInputSaysWhyAndWritesNothing() throws {
        let path = dir.appendingPathComponent("b.excalidraw").path
        XCTAssertThrowsError(try wait { done in
            CanvasRenderer.shared.add(.mermaid("this is not mermaid ((("), to: path, completion: done)
        })
        XCTAssertFalse(FileManager.default.fileExists(atPath: path))
        XCTAssertThrowsError(try wait { done in
            CanvasRenderer.shared.add(.elements([]), to: dir.appendingPathComponent("c.md").path, completion: done)
        }) { XCTAssertEqual($0 as? CanvasRenderer.Failure, .notACanvas) }
    }

    func testAnEmptyCanvasHasNoPicture() {
        let path = dir.appendingPathComponent("e.excalidraw").path
        try? CanvasFile.emptyScene.write(toFile: path, atomically: true, encoding: .utf8)
        XCTAssertThrowsError(try wait { done in CanvasRenderer.shared.png(of: path, scale: 1, dark: false, completion: done) })
    }

    /// The socket's way in: the router on a background thread, the real
    /// data source hopping to the main thread for the page.
    func testTheControlSocketAddsAndDrawsThroughTheRealDataSource() throws {
        let router = ControlRouter(dataSource: SeahelmControlDataSource())
        let path = dir.appendingPathComponent("socket.excalidraw").path
        let out = dir.appendingPathComponent("socket.png").path
        var added: ControlResult?
        var drawn: ControlResult?
        DispatchQueue.global().async {
            added = router.handle(method: "canvas.add", params: ["path": path, "mermaid": "flowchart TD\n  X --> Y"])
            drawn = router.handle(method: "canvas.png", params: ["path": path, "out": out, "scale": 1.0])
        }
        let deadline = Date().addingTimeInterval(30)
        while drawn == nil, Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
        guard case .ok(let a) = added else { return XCTFail("\(String(describing: added))") }
        XCTAssertGreaterThan(a["added"] as? Int ?? 0, 0)
        guard case .ok(let d) = drawn else { return XCTFail("\(String(describing: drawn))") }
        XCTAssertEqual(d["path"] as? String, out)
        XCTAssertGreaterThan(d["width"] as? Int ?? 0, 0)
        XCTAssertNotNil(NSImage(contentsOfFile: out))
    }

    // MARK: Helpers

    private func elements(_ path: String) throws -> [[String: Any]] {
        let json = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: path))) as? [String: Any]
        return (json?["elements"] as? [[String: Any]] ?? []).filter { ($0["isDeleted"] as? Bool) != true }
    }

    private func wait<T>(timeout: TimeInterval = 30,
                         _ start: (@escaping (Result<T, CanvasRenderer.Failure>) -> Void) -> Void) throws -> T {
        var outcome: Result<T, CanvasRenderer.Failure>?
        start { outcome = $0 }
        let deadline = Date().addingTimeInterval(timeout)
        while outcome == nil, Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        }
        guard let outcome else { throw CanvasRenderer.Failure.page("timed out") }
        return try outcome.get()
    }
}
