import XCTest
@testable import seahelm

final class FirstMateChatTests: XCTestCase {

    // MARK: - Helpers

    private func makeEvent(
        seq: UInt64,
        kind: MessageKind,
        ts: TimeInterval,
        text: String? = nil,
        tool: String? = nil,
        detail: String? = nil,
        count: Int = 1,
        isError: Bool? = nil
    ) -> MessageEvent {
        var event = MessageEvent(
            seq: seq,
            paneId: FirstMatePane.sessionName,
            paneSessionKey: FirstMatePane.sessionName,
            kind: kind,
            ts: Date(timeIntervalSince1970: ts)
        )
        event.text = text
        event.tool = tool
        event.detail = detail
        event.count = count
        event.isError = isError
        return event
    }

    // MARK: - FirstMateTimelineModel

    func testMergeMessagesDeduplicatesBySeqAndSortsAscending() {
        let older = [
            makeEvent(seq: 1, kind: .user, ts: 10, text: "first"),
            makeEvent(seq: 2, kind: .assistant, ts: 11, text: "old-2"),
        ]
        let incoming = [
            makeEvent(seq: 2, kind: .assistant, ts: 11, text: "updated-2"),
            makeEvent(seq: 3, kind: .user, ts: 12, text: "third"),
        ]
        let merged = FirstMateTimelineModel.mergeMessages(existing: older, incoming: incoming)
        XCTAssertEqual(merged.map(\.seq), [1, 2, 3])
        XCTAssertEqual(merged[1].text, "updated-2")
        XCTAssertEqual(FirstMateTimelineModel.oldestSeq(in: merged), 1)
    }

    func testBuildOrdersByTimestampAndFoldsConsecutiveToolCalls() {
        // Assistant prose flushed later (higher seq) with an earlier timestamp sits above the tool calls it introduces.
        let messages = [
            makeEvent(seq: 1, kind: .user, ts: 100, text: "Check auth across repos"),
            makeEvent(seq: 2, kind: .tool, ts: 102, tool: "Read", detail: "tasks/auth.md"),
            makeEvent(seq: 3, kind: .tool, ts: 103, tool: "Bash", detail: "git status", count: 2, isError: true),
            makeEvent(seq: 4, kind: .assistant, ts: 101, text: "Let me inspect the docs first."),
            makeEvent(seq: 5, kind: .assistant, ts: 105, text: "All checked."),
        ]

        let items = FirstMateTimelineModel.build(from: messages)
        XCTAssertEqual(items.count, 4)

        guard case .user("Check auth across repos") = items[0].kind else {
            return XCTFail("Expected user message first, got \(items[0].kind)")
        }
        guard case .assistant("Let me inspect the docs first.") = items[1].kind else {
            return XCTFail("Expected earlier-timestamp assistant prose before tool run, got \(items[1].kind)")
        }
        guard case .toolGroup(let group) = items[2].kind else {
            return XCTFail("Expected folded tool group, got \(items[2].kind)")
        }
        XCTAssertEqual(group.key, 2)
        XCTAssertTrue(group.isFoldable)
        XCTAssertEqual(group.calls.count, 2)
        XCTAssertEqual(group.totalCount, 3)
        XCTAssertTrue(group.isError)
        XCTAssertNil(group.uniformTool)
        XCTAssertEqual(group.latestDetailSummary, "Bash git status")
        XCTAssertFalse(group.isLive)

        guard case .assistant("All checked.") = items[3].kind else {
            return XCTFail("Expected closing assistant reply, got \(items[3].kind)")
        }
    }

    func testSingleToolCallDoesNotFoldAndTrailingBusyMarksLive() {
        let messages = [
            makeEvent(seq: 10, kind: .tool, ts: 200, tool: "Read", detail: "standing-orders.md"),
        ]
        let items = FirstMateTimelineModel.build(from: messages, isBusy: true)
        XCTAssertEqual(items.count, 1)
        guard case .toolGroup(let group) = items[0].kind else {
            return XCTFail("Expected toolGroup")
        }
        XCTAssertFalse(group.isFoldable)
        XCTAssertEqual(group.uniformTool, "Read")
        XCTAssertEqual(group.latestDetailSummary, "standing-orders.md")
        XCTAssertTrue(group.isLive)
    }

    func testLatestDecisionOnlyDropsEarlierSuggestions() {
        let messages = [
            makeEvent(seq: 1, kind: .decision, ts: 10, text: "A · B"),
            makeEvent(seq: 2, kind: .assistant, ts: 11, text: "First reply"),
            makeEvent(seq: 3, kind: .decision, ts: 12, text: "C · D"),
            makeEvent(seq: 4, kind: .assistant, ts: 13, text: "Second reply"),
        ]
        let items = FirstMateTimelineModel.build(from: messages)
        let decisions = items.compactMap { item -> [String]? in
            if case .decision(let opts) = item.kind { return opts }
            return nil
        }
        XCTAssertEqual(decisions, [["C", "D"]])
    }

    // MARK: - MarkdownBlockParser

    func testMarkdownParserHandlesHeadingsListsCodeQuotesTablesAndBreaks() {
        let md = """
        # Plan Title

        Intro **bold** and `code`.

        - [x] Done step
        - [ ] Pending step

        1. First item
        2. Second item

        > Important note
        > second line

        ```swift
        let x = 42
        ```

        | Repo | Status |
        | --- | --- |
        | api | Ready |
        | web | WIP |

        ---
        """

        let blocks = MarkdownBlockParser.parse(md)
        XCTAssertEqual(blocks, [
            .heading(level: 1, text: "Plan Title"),
            .paragraph("Intro **bold** and `code`."),
            .bulletList([
                MarkdownListItem(text: "Done step", checked: true),
                MarkdownListItem(text: "Pending step", checked: false),
            ]),
            .orderedList([
                MarkdownOrderedItem(number: 1, text: "First item"),
                MarkdownOrderedItem(number: 2, text: "Second item"),
            ]),
            .blockquote("Important note\nsecond line"),
            .codeBlock(language: "swift", code: "let x = 42"),
            .table(headers: ["Repo", "Status"], rows: [["api", "Ready"], ["web", "WIP"]]),
            .thematicBreak,
        ])
    }

    // MARK: - FirstMateMarkdownFiles

    func testMarkdownFileDiscoveryAndResolution() throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("seahelm-fm-docs-\(UUID().uuidString)")
        try fm.createDirectory(at: dir.appendingPathComponent("tasks"), withIntermediateDirectories: true)
        try fm.createDirectory(at: dir.appendingPathComponent(".claude"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }

        try "# Orders".write(to: dir.appendingPathComponent("standing-orders.md"), atomically: true, encoding: .utf8)
        try "# Auth".write(to: dir.appendingPathComponent("tasks/auth.md"), atomically: true, encoding: .utf8)
        try "# Managed".write(to: dir.appendingPathComponent("CLAUDE.md"), atomically: true, encoding: .utf8)
        try "# Hidden".write(to: dir.appendingPathComponent(".claude/secret.md"), atomically: true, encoding: .utf8)

        let listed = FirstMateMarkdownFiles.list(in: dir.path)
        XCTAssertEqual(listed, ["standing-orders.md", "tasks/auth.md"])

        XCTAssertEqual(
            FirstMateMarkdownFiles.resolve("tasks/auth.md#L12", baseDirectory: dir.path),
            dir.appendingPathComponent("tasks/auth.md").standardizedFileURL.path
        )
        XCTAssertNil(FirstMateMarkdownFiles.resolve("tasks/missing.md", baseDirectory: dir.path))

        let reply = "Updated `tasks/auth.md` and see [orders](standing-orders.md) plus `tasks/auth.md` again."
        let refs = FirstMateMarkdownFiles.referencedMarkdownFiles(in: reply, baseDirectory: dir.path)
        XCTAssertEqual(refs.map(\.label), ["standing-orders.md", "tasks/auth.md"])
    }

    // MARK: - DashboardViewController First Mate Chat Mode

    @MainActor
    func testDashboardFirstMateChatModeSwitchesActiveContextAndNotifies() {
        let dashboard = DashboardViewController()
        dashboard.loadViewIfNeeded()
        let island = IslandModel()
        dashboard.configureFirstMateChat(islandModel: island)

        var modeChanges: [Bool] = []
        dashboard.onFirstMateChatModeChange = { modeChanges.append($0) }

        XCTAssertFalse(dashboard.isShowingFirstMateChat)
        dashboard.setFirstMateChatVisible(true)
        XCTAssertTrue(dashboard.isShowingFirstMateChat)
        XCTAssertEqual(dashboard.activeContextPath, FirstMatePane.directory)
        XCTAssertEqual(modeChanges, [true])

        dashboard.setFirstMateChatVisible(false)
        XCTAssertFalse(dashboard.isShowingFirstMateChat)
        XCTAssertNotEqual(dashboard.activeContextPath, FirstMatePane.directory)
        XCTAssertEqual(modeChanges, [true, false])
    }
}
