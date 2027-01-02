import Foundation

/// A single tool invocation preserved with its full detail for expandable tool groups.
struct FirstMateToolCall: Equatable, Identifiable {
    let id: UInt64 // MessageEvent.seq
    let tool: String
    let detail: String
    let count: Int
    let isError: Bool
    let ts: Date

    /// Non-redundant detail (mirrors `seahelm-web/tool-group.js`: tools without
    /// arguments repeat their own name as detail).
    var meaningfulDetail: String {
        let trimmed = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed == tool ? "" : trimmed
    }
}

/// One tool call or a consecutive run of tool calls folded into a single
/// expandable row (matching `seahelm-web/tool-group.js`).
struct FirstMateToolGroup: Equatable {
    /// Keyed by the first call's `seq`, so an expanded run stays open while
    /// additional tool calls stream into it.
    let key: UInt64
    let calls: [FirstMateToolCall]
    let isLive: Bool

    var totalCount: Int {
        calls.reduce(0) { $0 + max(1, $1.count) }
    }

    var isError: Bool {
        calls.contains(where: \.isError)
    }

    /// True when every call in the run is the same tool name.
    var uniformTool: String? {
        let names = Set(calls.map(\.tool).filter { !$0.isEmpty })
        return names.count == 1 ? names.first : nil
    }

    var latestCall: FirstMateToolCall? { calls.last }

    /// Single-line detail tail for the collapsed summary row.
    var latestDetailSummary: String {
        guard let last = latestCall else { return "" }
        let tail = last.meaningfulDetail
        if uniformTool != nil { return tail }
        return [last.tool, tail].filter { !$0.isEmpty }.joined(separator: " ")
    }

    /// Fold into a disclosure group only when there are 2+ tool rows; a single
    /// tool call renders directly on one line.
    var isFoldable: Bool { calls.count >= 2 }
}

/// Full-page First Mate conversation item. Unlike the Island's compact
/// `ConversationItem`, assistant replies stay whole (block Markdown) and tool
/// runs preserve every call's detail so the user can inspect what happened.
struct FirstMateChatItem: Equatable, Identifiable {
    enum Kind: Equatable {
        case user(String)
        case assistant(String)
        case toolGroup(FirstMateToolGroup)
        case thinking(String)
        case note(String)
        case brief(String)
        case decision([String])
        case event(headline: String, full: String, style: FirstMateEventText.Style)
        case card(CardTimelineEntry)
    }

    let id: String
    let seq: UInt64
    let kind: Kind
    let ts: Date

    var isSectionStart: Bool {
        switch kind {
        case .user, .event, .brief, .card: return true
        default: return false
        }
    }
}

enum FirstMateTimelineModel {
    /// Merge two message lists by `seq`, preserving ascending sequence order.
    /// Newer versions of an existing `seq` replace older ones.
    static func mergeMessages(existing: [MessageEvent], incoming: [MessageEvent]) -> [MessageEvent] {
        var bySeq: [UInt64: MessageEvent] = [:]
        bySeq.reserveCapacity(existing.count + incoming.count)
        for msg in existing { bySeq[msg.seq] = msg }
        for msg in incoming { bySeq[msg.seq] = msg }
        return bySeq.values.sorted { $0.seq < $1.seq }
    }

    /// Lowest `seq` in the message list — cursor for `CoreMessages.history(beforeSeq:)`.
    static func oldestSeq(in messages: [MessageEvent]) -> UInt64? {
        messages.map(\.seq).min()
    }

    /// Build full-page timeline items from raw `MessageEvent`s and live `Card`s.
    static func build(
        from messages: [MessageEvent],
        liveCards: [Card] = [],
        sourceLabels: [String: String] = [:],
        isBusy: Bool = false
    ) -> [FirstMateChatItem] {
        // Display order follows timestamp, breaking ties by sequence number
        // (matching `seahelm-web/message-timeline.js`: prose flushed from a
        // transcript arrives with a higher seq than the tool hook it explains).
        let ordered = messages.sorted { lhs, rhs in
            if lhs.ts != rhs.ts { return lhs.ts < rhs.ts }
            return lhs.seq < rhs.seq
        }

        var cardEntries = CardTimelineEntry.merged(from: messages)
        let firstMateDecisionOptions = cardEntries
            .filter { $0.sourcePane == FirstMatePane.sessionName || $0.sourceLabel == FirstMatePane.project }
            .map(\.options)
            + liveCards.filter { $0.paneSessionKey == FirstMatePane.sessionName }.map(\.options)

        let rowCardIDs = Set(cardEntries.map(\.id))
        var nextSeq = messages.map(\.seq).max() ?? 0
        let fallbackCards = liveCards
            .filter { !rowCardIDs.contains($0.id) }
            .sorted { $0.createdAt < $1.createdAt }
        for card in fallbackCards {
            nextSeq &+= 1
            let isFirstMate = card.paneSessionKey == FirstMatePane.sessionName || card.isFirstMates
            let worktreeName = WorktreeRef.name(branch: card.branch, path: card.worktreePath)
            let sourceLabel = isFirstMate ? FirstMatePane.project
                : (sourceLabels[card.id] ?? (worktreeName.isEmpty ? card.project : worktreeName))
            cardEntries.append(CardTimelineEntry(
                id: card.id,
                sequence: nextSeq,
                createdAt: card.createdAt,
                updatedAt: card.createdAt,
                cardKind: card.kind.rawValue,
                sourcePane: card.paneSessionKey,
                sourceLabel: sourceLabel,
                text: card.message,
                options: card.options,
                state: .pending,
                option: nil,
                via: nil
            ))
        }

        let entriesByFirstSeq = Dictionary(cardEntries.map { ($0.sequence, $0) }, uniquingKeysWith: { first, _ in first })
        var insertedCardIDs: Set<String> = []

        var out: [FirstMateChatItem] = []
        var toolRun: [FirstMateToolCall] = []
        var heldDecision: FirstMateChatItem?

        func flushTools(live: Bool) {
            guard let first = toolRun.first else { return }
            let group = FirstMateToolGroup(key: first.id, calls: toolRun, isLive: live)
            out.append(FirstMateChatItem(
                id: "tools:\(first.id)",
                seq: first.id,
                kind: .toolGroup(group),
                ts: first.ts
            ))
            toolRun = []
        }

        func flushDecision() {
            if let decision = heldDecision {
                out.append(decision)
                heldDecision = nil
            }
        }

        for m in ordered {
            let text = (m.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            switch m.kind {
            case .card:
                if let entry = entriesByFirstSeq[m.seq], insertedCardIDs.insert(entry.id).inserted {
                    flushTools(live: false)
                    flushDecision()
                    out.append(FirstMateChatItem(
                        id: "card:\(entry.id)",
                        seq: entry.sequence,
                        kind: .card(entry),
                        ts: entry.createdAt
                    ))
                }
            case .tool:
                let toolName = (m.tool ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !toolName.isEmpty else { continue }
                toolRun.append(FirstMateToolCall(
                    id: m.seq,
                    tool: toolName,
                    detail: m.detail ?? "",
                    count: max(1, m.count),
                    isError: m.isError == true,
                    ts: m.ts
                ))
            case .user where text.hasPrefix("[seahelm"):
                flushTools(live: false)
                flushDecision()
                let parsed = FirstMateEventText.parse(text)
                out.append(FirstMateChatItem(
                    id: "event:\(m.seq)",
                    seq: m.seq,
                    kind: .event(headline: parsed.headline, full: text, style: parsed.style),
                    ts: m.ts
                ))
            case .user where !text.isEmpty:
                flushTools(live: false)
                flushDecision()
                out.append(FirstMateChatItem(
                    id: "msg:\(m.seq)",
                    seq: m.seq,
                    kind: .user(text),
                    ts: m.ts
                ))
            case .assistant where !text.isEmpty:
                flushTools(live: false)
                out.append(FirstMateChatItem(
                    id: "msg:\(m.seq)",
                    seq: m.seq,
                    kind: .assistant(text),
                    ts: m.ts
                ))
                flushDecision()
            case .thinking where !text.isEmpty:
                flushTools(live: false)
                out.append(FirstMateChatItem(
                    id: "thinking:\(m.seq)",
                    seq: m.seq,
                    kind: .thinking(text),
                    ts: m.ts
                ))
            case .note where !text.isEmpty:
                flushTools(live: false)
                flushDecision()
                out.append(FirstMateChatItem(
                    id: "note:\(m.seq)",
                    seq: m.seq,
                    kind: .note(text),
                    ts: m.ts
                ))
            case .brief where !text.isEmpty:
                flushTools(live: false)
                flushDecision()
                out.append(FirstMateChatItem(
                    id: "brief:\(m.seq)",
                    seq: m.seq,
                    kind: .brief(text),
                    ts: m.ts
                ))
            case .decision where !text.isEmpty:
                flushTools(live: false)
                flushDecision()
                let options = text
                    .components(separatedBy: " · ")
                    .map { $0.trimmingCharacters(in: .whitespaces) }
                    .filter { !$0.isEmpty }
                if firstMateDecisionOptions.contains(options) { continue }
                if options.count > 1 {
                    heldDecision = FirstMateChatItem(
                        id: "decision:\(m.seq)",
                        seq: m.seq,
                        kind: .decision(options),
                        ts: m.ts
                    )
                } else {
                    out.append(FirstMateChatItem(
                        id: "note:\(m.seq)",
                        seq: m.seq,
                        kind: .note(text),
                        ts: m.ts
                    ))
                }
            case .status where m.status == AgentStatus.error.rawValue:
                flushTools(live: false)
                flushDecision()
                out.append(FirstMateChatItem(
                    id: "status:\(m.seq)",
                    seq: m.seq,
                    kind: .note("Stopped with an error"),
                    ts: m.ts
                ))
            default:
                continue
            }
        }

        flushTools(live: isBusy)
        flushDecision()

        for entry in cardEntries where !insertedCardIDs.contains(entry.id) {
            out.append(FirstMateChatItem(
                id: "card:\(entry.id)",
                seq: entry.sequence,
                kind: .card(entry),
                ts: entry.createdAt
            ))
        }

        return latestDecisionOnly(out)
    }

    static func latestDecisionOnly(_ items: [FirstMateChatItem]) -> [FirstMateChatItem] {
        guard let last = items.lastIndex(where: { if case .decision = $0.kind { return true }; return false }) else {
            return items
        }
        return items.enumerated().compactMap { index, item in
            if case .decision = item.kind, index != last { return nil }
            return item
        }
    }

    /// Filter the timeline down to pending todo cards when the user toggles the filter pill.
    static func filtered(_ items: [FirstMateChatItem], onlyPendingTodos: Bool, liveCards: [Card]) -> [FirstMateChatItem] {
        guard onlyPendingTodos else { return items }
        let liveByID = Dictionary(liveCards.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        return items.filter { item in
            guard case let .card(entry) = item.kind else { return false }
            guard let live = liveByID[entry.id] else { return false }
            return entry.effectiveState(liveCard: live) == .pending && live.needsUser
        }
    }
}

/// Discovery & resolution of Markdown docs under First Mate's workspace directory
/// (`~/.config/seahelm/first-mate/`) and explicit absolute paths mentioned in chat.
enum FirstMateMarkdownFiles {
    /// Lists relative `.md` / `.markdown` file paths inside `directory`,
    /// ignoring hidden folders (`.claude`, `.git`, `.history`) and managed
    /// instruction shims (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).
    static func list(in directory: String = FirstMatePane.directory) -> [String] {
        let fm = FileManager.default
        let root = URL(fileURLWithPath: directory, isDirectory: true).standardizedFileURL
        guard let enumerator = fm.enumerator(
            at: root,
            includingPropertiesForKeys: [.isDirectoryKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }

        let managed: Set<String> = ["CLAUDE.md", "AGENTS.md", "GEMINI.md"]
        var found: [(rel: String, mtime: Date)] = []

        for case let url as URL in enumerator {
            let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .contentModificationDateKey])
            if values?.isDirectory == true { continue }
            let ext = url.pathExtension.lowercased()
            guard ext == "md" || ext == "markdown" else { continue }
            let std = url.standardizedFileURL
            let prefix = root.path.hasSuffix("/") ? root.path : root.path + "/"
            guard std.path.hasPrefix(prefix) else { continue }
            let rel = String(std.path.dropFirst(prefix.count))
            if managed.contains(rel) { continue }
            found.append((rel, values?.contentModificationDate ?? .distantPast))
        }

        // Standing orders first, then most recently edited.
        return found.sorted { lhs, rhs in
            if lhs.rel == "standing-orders.md" { return true }
            if rhs.rel == "standing-orders.md" { return false }
            if lhs.mtime != rhs.mtime { return lhs.mtime > rhs.mtime }
            return lhs.rel < rhs.rel
        }.map(\.rel)
    }

    /// Resolves a candidate file path mentioned in chat (e.g. `tasks/auth.md`,
    /// `standing-orders.md`, `~/.config/seahelm/first-mate/plan.md`, or an
    /// absolute path) to an existing file path on disk.
    static func resolve(_ raw: String, baseDirectory: String = FirstMatePane.directory) -> String? {
        var cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return nil }
        if cleaned.hasPrefix("file://"), let url = URL(string: cleaned), url.isFileURL {
            cleaned = url.path
        }
        // Strip optional `#L12` or `:12` line suffixes before checking disk.
        if let hash = cleaned.firstIndex(of: "#") {
            cleaned = String(cleaned[..<hash])
        }
        let expanded = (cleaned as NSString).expandingTildeInPath
        let fm = FileManager.default
        if expanded.hasPrefix("/") {
            var isDir: ObjCBool = false
            if fm.fileExists(atPath: expanded, isDirectory: &isDir), !isDir.boolValue {
                return URL(fileURLWithPath: expanded).standardizedFileURL.path
            }
            return nil
        }
        let candidate = URL(fileURLWithPath: baseDirectory, isDirectory: true)
            .appendingPathComponent(expanded)
            .standardizedFileURL.path
        var isDir: ObjCBool = false
        if fm.fileExists(atPath: candidate, isDirectory: &isDir), !isDir.boolValue {
            return candidate
        }
        return nil
    }

    /// Extracts deduplicated `.md` / `.markdown` file references from a Markdown
    /// message (both inline backtick tokens and markdown links) that exist on disk.
    static func referencedMarkdownFiles(
        in text: String,
        baseDirectory: String = FirstMatePane.directory
    ) -> [(label: String, path: String)] {
        var seen: Set<String> = []
        var results: [(label: String, path: String)] = []

        func consider(_ candidate: String) {
            let trimmed = candidate.trimmingCharacters(in: CharacterSet(charactersIn: "`'\"()[]<>.,;:"))
            guard trimmed.lowercased().hasSuffix(".md") || trimmed.lowercased().hasSuffix(".markdown") else { return }
            guard let resolved = resolve(trimmed, baseDirectory: baseDirectory) else { return }
            guard seen.insert(resolved).inserted else { return }
            let prefix = baseDirectory.hasSuffix("/") ? baseDirectory : baseDirectory + "/"
            let label = resolved.hasPrefix(prefix)
                ? String(resolved.dropFirst(prefix.count))
                : URL(fileURLWithPath: resolved).lastPathComponent
            results.append((label, resolved))
        }

        // 1. Markdown links: [text](target)
        if let linkRegex = try? NSRegularExpression(pattern: #"\[[^\]]+\]\(([^)\s]+)\)"#) {
            let ns = text as NSString
            for match in linkRegex.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
                consider(ns.substring(with: match.range(at: 1)))
            }
        }
        // 2. Inline code spans: `path/to/doc.md`
        if let codeRegex = try? NSRegularExpression(pattern: #"`([^`\n]+)`"#) {
            let ns = text as NSString
            for match in codeRegex.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
                consider(ns.substring(with: match.range(at: 1)))
            }
        }
        // 3. Bare paths ending in .md/.markdown
        if let bareRegex = try? NSRegularExpression(pattern: #"(?:~|/)?[\w./-]+\.(?:md|markdown)\b"#) {
            let ns = text as NSString
            for match in bareRegex.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
                consider(ns.substring(with: match.range))
            }
        }
        return results
    }
}
