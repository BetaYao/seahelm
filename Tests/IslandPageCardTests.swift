import XCTest
@testable import seahelm

/// Page cards in the app: the core's `page` card read, the island showing its
/// page in place of the timeline, and the gate on what a page may send.
final class IslandPageCardTests: XCTestCase {
    private func pageCard(id: String = "c-1", options: [String] = ["A", "B"]) -> Card {
        Card(id: id, kind: .page, message: "Two plans", options: options,
             page: Card.PageRef(pageID: "plans", title: "Two plans", rev: 1, stateRev: 1))
    }

    func testPageCardsReadTheCoreShape() {
        let row: [String: Any] = [
            "id": "c-7", "kind": "page", "pane_session_key": "s", "message": "Two plans",
            "options": ["A"], "labels": ["A"],
            "page": ["page_id": "plans", "title": "Two plans", "rev": 3, "state_rev": 5],
        ]
        let card = Card(json: row, terminalID: { _, _ in nil })
        XCTAssertEqual(card?.kind, .page)
        XCTAssertEqual(card?.page, Card.PageRef(pageID: "plans", title: "Two plans", rev: 3, stateRev: 5))
        // Other kinds carry no page even if one is in the row.
        var other = row
        other["kind"] = "suggestion"
        XCTAssertNil(Card(json: other, terminalID: { _, _ in nil })?.page)
    }

    func testAPageCardIsActionableEvenWithoutOptions() {
        XCTAssertTrue(IslandModel.shouldOpen(for: [pageCard(options: [])]))
        XCTAssertFalse(IslandModel.shouldOpen(for: [Card(id: "n", kind: .suggestion, message: "note")]))
    }

    func testOpeningAPageReplacesTheTimelineUntilBackEscapeOrClose() {
        let model = IslandModel()
        let card = pageCard()
        model.orders = [card]
        model.open(reason: .hover)
        model.openPage(card)
        XCTAssertEqual(model.openPageCard?.id, "c-1")
        XCTAssertEqual(model.openReason, .click, "a page holds the island open")
        // Esc leaves the page before it closes the island.
        XCTAssertTrue(model.escape())
        XCTAssertNil(model.openPageCard)
        XCTAssertTrue(model.isOpened)
        model.openPage(card)
        model.closePage()
        XCTAssertNil(model.openPageCard)
        model.openPage(card)
        model.close()
        XCTAssertNil(model.openPageCard, "the next open starts on the timeline")
    }

    func testAPageThatGoesHandsTheSurfaceBack() {
        let model = IslandModel()
        let card = pageCard()
        model.orders = [card]
        model.open(reason: .click)
        model.openPage(card)
        model.orders = []
        XCTAssertNil(model.openPageCard)
    }

    func testAPageCardThatPopsTheIslandOpensOnItsPage() {
        let model = IslandModel()
        model.orders = [pageCard(), Card(id: "s", kind: .suggestion, message: "next", options: ["go"])]
        model.open(reason: .event, targetCardID: "c-1")
        XCTAssertEqual(model.openPageCard?.id, "c-1")
        model.close()
        model.open(reason: .event, targetCardID: "s")
        XCTAssertNil(model.openPageCard)
    }

    func testOnlySuggestionCardsAreNotOpenedAsPages() {
        let model = IslandModel()
        let suggestion = Card(id: "s", kind: .suggestion, message: "next", options: ["go"])
        model.orders = [suggestion]
        model.open(reason: .click)
        model.openPage(suggestion)
        XCTAssertNil(model.openPageCard)
    }

    func testTheDocumentPutsTheCSPAndRuntimeAheadOfThePage() {
        let doc = PageDocument.build(html: "<p>hi</p>", state: ["a": "</script><b>"])
        let csp = doc.range(of: "Content-Security-Policy")!.lowerBound
        let script = doc.range(of: "<script>")!.lowerBound
        let page = doc.range(of: "<p>hi</p>")!.lowerBound
        let style = doc.range(of: "@layer seahelm")!.lowerBound
        XCTAssertLessThan(csp, style)
        XCTAssertLessThan(style, page, "seahelm's look comes before, and under, the page's own CSS")
        XCTAssertLessThan(csp, script)
        XCTAssertLessThan(script, page)
        XCTAssertFalse(doc.contains("</script><b>"), "state cannot close the runtime")
        XCTAssertTrue(PageDocument.csp.contains("default-src 'none'"))
        XCTAssertEqual(PageDocument.scriptJSON(nil), "null")
    }

    func testAnActionNeedsARecentUserEvent() {
        let act: [String: Any] = ["type": "act", "name": " pick ", "data": "{\"plan\":\"B\"}"]
        let ok = PageDocument.accept(act, sinceUserEvent: 0.2, recent: [])
        XCTAssertEqual(ok?.0, "pick")
        XCTAssertEqual((ok?.1 as? [String: Any])?["plan"] as? String, "B")
        XCTAssertNil(PageDocument.accept(act, sinceUserEvent: 5, recent: []), "a page acting on its own is refused")
        XCTAssertNil(PageDocument.accept(act, sinceUserEvent: -1, recent: []))
        let now = Date()
        let burst = (0..<5).map { now.addingTimeInterval(-0.1 * Double($0)) }
        XCTAssertNil(PageDocument.accept(act, sinceUserEvent: 0.1, recent: burst, now: now), "at most five a second")
        XCTAssertNil(PageDocument.accept(["type": "act", "name": "", "data": "null"], sinceUserEvent: 0.1, recent: []))
        XCTAssertNil(PageDocument.accept(["type": "act", "name": "a\nb", "data": "null"], sinceUserEvent: 0.1, recent: []))
        XCTAssertNil(PageDocument.accept(["type": "act", "name": "x", "data": "{not json"], sinceUserEvent: 0.1, recent: []))
        XCTAssertNil(PageDocument.accept(["type": "resize", "name": "x"], sinceUserEvent: 0.1, recent: []))
        XCTAssertNotNil(PageDocument.accept(["type": "act", "name": "close"], sinceUserEvent: 0.1, recent: []), "no data is null")
    }
}
