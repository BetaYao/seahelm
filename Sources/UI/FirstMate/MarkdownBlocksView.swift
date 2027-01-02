import AppKit
import SwiftUI

// MARK: - Block-level Markdown AST

struct MarkdownListItem: Equatable {
    let text: String
    /// Non-nil for GitHub task list items (`- [ ]` / `- [x]`).
    let checked: Bool?
}

struct MarkdownOrderedItem: Equatable {
    let number: Int
    let text: String
}

enum MarkdownBlock: Equatable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case codeBlock(language: String?, code: String)
    case bulletList([MarkdownListItem])
    case orderedList([MarkdownOrderedItem])
    case blockquote(String)
    case table(headers: [String], rows: [[String]])
    case thematicBreak
}

// MARK: - Lightweight block-level Markdown parser

enum MarkdownBlockParser {
    static func parse(_ markdown: String) -> [MarkdownBlock] {
        let normalized = markdown
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var blocks: [MarkdownBlock] = []
        var i = 0

        while i < lines.count {
            let line = lines[i]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                i += 1
                continue
            }

            // Fenced code block (``` or ~~~)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let fence = trimmed.hasPrefix("```") ? "```" : "~~~"
                let lang = String(trimmed.dropFirst(3)).trimmingCharacters(in: .whitespaces)
                i += 1
                var codeLines: [String] = []
                while i < lines.count {
                    if lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                        i += 1
                        break
                    }
                    codeLines.append(lines[i])
                    i += 1
                }
                blocks.append(.codeBlock(language: lang.isEmpty ? nil : lang, code: codeLines.joined(separator: "\n")))
                continue
            }

            // Thematic break (---, ***, ___)
            if isThematicBreak(trimmed) {
                blocks.append(.thematicBreak)
                i += 1
                continue
            }

            // ATX heading (# .. ######)
            if let (level, text) = parseHeading(trimmed) {
                blocks.append(.heading(level: level, text: text))
                i += 1
                continue
            }

            // GFM Table (header row + separator row)
            if i + 1 < lines.count,
               line.contains("|"),
               isTableSeparator(lines[i + 1]) {
                let headers = splitTableRow(line)
                i += 2
                var rows: [[String]] = []
                while i < lines.count {
                    let rowLine = lines[i]
                    let rowTrimmed = rowLine.trimmingCharacters(in: .whitespaces)
                    if rowTrimmed.isEmpty || !rowLine.contains("|") { break }
                    var cells = splitTableRow(rowLine)
                    if cells.count < headers.count {
                        cells.append(contentsOf: repeatElement("", count: headers.count - cells.count))
                    } else if cells.count > headers.count {
                        cells = Array(cells.prefix(headers.count))
                    }
                    rows.append(cells)
                    i += 1
                }
                blocks.append(.table(headers: headers, rows: rows))
                continue
            }

            // Blockquote
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while i < lines.count {
                    let qTrim = lines[i].trimmingCharacters(in: .whitespaces)
                    guard qTrim.hasPrefix(">") else { break }
                    var body = String(qTrim.dropFirst())
                    if body.hasPrefix(" ") { body.removeFirst() }
                    quoteLines.append(body)
                    i += 1
                }
                blocks.append(.blockquote(quoteLines.joined(separator: "\n")))
                continue
            }

            // Unordered / task list
            if parseBulletItem(line) != nil {
                var items: [MarkdownListItem] = []
                while i < lines.count {
                    if let item = parseBulletItem(lines[i]) {
                        items.append(item)
                        i += 1
                    } else if lines[i].hasPrefix("  ") || lines[i].hasPrefix("\t"),
                              let last = items.popLast() {
                        let cont = lines[i].trimmingCharacters(in: .whitespaces)
                        if !cont.isEmpty {
                            items.append(MarkdownListItem(text: last.text + "\n" + cont, checked: last.checked))
                        } else {
                            items.append(last)
                        }
                        i += 1
                    } else {
                        break
                    }
                }
                blocks.append(.bulletList(items))
                continue
            }

            // Ordered list
            if parseOrderedItem(line) != nil {
                var items: [MarkdownOrderedItem] = []
                while i < lines.count {
                    if let item = parseOrderedItem(lines[i]) {
                        items.append(item)
                        i += 1
                    } else if lines[i].hasPrefix("  ") || lines[i].hasPrefix("\t"),
                              let last = items.popLast() {
                        let cont = lines[i].trimmingCharacters(in: .whitespaces)
                        if !cont.isEmpty {
                            items.append(MarkdownOrderedItem(number: last.number, text: last.text + "\n" + cont))
                        } else {
                            items.append(last)
                        }
                        i += 1
                    } else {
                        break
                    }
                }
                blocks.append(.orderedList(items))
                continue
            }

            // Paragraph: collect lines until blank or next block opener.
            var paraLines: [String] = []
            while i < lines.count {
                let candidate = lines[i]
                let cTrim = candidate.trimmingCharacters(in: .whitespaces)
                if cTrim.isEmpty { break }
                if !paraLines.isEmpty && startsNewBlock(lines: lines, at: i) { break }
                paraLines.append(candidate)
                i += 1
            }
            blocks.append(.paragraph(paraLines.joined(separator: "\n")))
        }

        return blocks
    }

    private static func startsNewBlock(lines: [String], at index: Int) -> Bool {
        let line = lines[index]
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") { return true }
        if isThematicBreak(trimmed) { return true }
        if parseHeading(trimmed) != nil { return true }
        if trimmed.hasPrefix(">") { return true }
        if parseBulletItem(line) != nil { return true }
        if parseOrderedItem(line) != nil { return true }
        if index + 1 < lines.count, line.contains("|"), isTableSeparator(lines[index + 1]) { return true }
        return false
    }

    private static func isThematicBreak(_ trimmed: String) -> Bool {
        let noSpaces = trimmed.filter { $0 != " " && $0 != "\t" }
        guard noSpaces.count >= 3 else { return false }
        return noSpaces.allSatisfy { $0 == "-" }
            || noSpaces.allSatisfy { $0 == "*" }
            || noSpaces.allSatisfy { $0 == "_" }
    }

    private static func parseHeading(_ trimmed: String) -> (Int, String)? {
        var hashes = 0
        for ch in trimmed {
            if ch == "#" { hashes += 1 } else { break }
        }
        guard (1...6).contains(hashes) else { return nil }
        let rest = trimmed.dropFirst(hashes)
        guard rest.first == " " || rest.first == "\t" else { return nil }
        let text = rest.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return nil }
        return (hashes, text)
    }

    private static func parseBulletItem(_ line: String) -> MarkdownListItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 2,
              let first = trimmed.first, first == "-" || first == "*" || first == "+" else { return nil }
        let afterMarker = trimmed.dropFirst()
        guard afterMarker.first == " " || afterMarker.first == "\t" else { return nil }
        let body = afterMarker.trimmingCharacters(in: .whitespaces)
        if body.hasPrefix("[ ] ") {
            return MarkdownListItem(text: String(body.dropFirst(4)), checked: false)
        }
        if body.hasPrefix("[x] ") || body.hasPrefix("[X] ") {
            return MarkdownListItem(text: String(body.dropFirst(4)), checked: true)
        }
        return MarkdownListItem(text: body, checked: nil)
    }

    private static func parseOrderedItem(_ line: String) -> MarkdownOrderedItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        let digits = trimmed.prefix { $0.isNumber }
        guard !digits.isEmpty, let num = Int(digits) else { return nil }
        let rest = trimmed.dropFirst(digits.count)
        guard rest.first == "." || rest.first == ")" else { return nil }
        let afterPunct = rest.dropFirst()
        guard afterPunct.first == " " || afterPunct.first == "\t" else { return nil }
        return MarkdownOrderedItem(number: num, text: afterPunct.trimmingCharacters(in: .whitespaces))
    }

    private static func isTableSeparator(_ line: String) -> Bool {
        let cells = splitTableRow(line)
        guard !cells.isEmpty else { return false }
        return cells.allSatisfy { cell in
            let t = cell.trimmingCharacters(in: .whitespaces)
            guard t.count >= 3 else { return false }
            let core = t.trimmingCharacters(in: CharacterSet(charactersIn: ":"))
            return !core.isEmpty && core.allSatisfy { $0 == "-" }
        }
    }

    private static func splitTableRow(_ line: String) -> [String] {
        var s = line.trimmingCharacters(in: .whitespaces)
        if s.hasPrefix("|") { s.removeFirst() }
        if s.hasSuffix("|") { s.removeLast() }
        return s.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }
}

// MARK: - SwiftUI Block Markdown View

struct MarkdownBlocksView: View {
    let text: String
    var baseDirectory: String = FirstMatePane.directory
    var onOpenFile: ((String) -> Void)?

    private var blocks: [MarkdownBlock] { MarkdownBlockParser.parse(text) }
    private var linkedDocs: [(label: String, path: String)] {
        FirstMateMarkdownFiles.referencedMarkdownFiles(in: text, baseDirectory: baseDirectory)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
            if !linkedDocs.isEmpty, let onOpenFile {
                docChips(linkedDocs, onOpenFile: onOpenFile)
            }
        }
        .environment(\.openURL, OpenURLAction { url in
            if url.isFileURL {
                onOpenFile?(url.path)
                return .handled
            }
            if let resolved = FirstMateMarkdownFiles.resolve(url.absoluteString, baseDirectory: baseDirectory) {
                onOpenFile?(resolved)
                return .handled
            }
            NSWorkspace.shared.open(url)
            return .handled
        })
    }

    @ViewBuilder
    private func blockView(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let title):
            inlineText(title)
                .font(headingFont(level))
                .foregroundStyle(Color(nsColor: SemanticColors.text))
                .padding(.top, level <= 2 ? 6 : 3)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

        case .paragraph(let body):
            inlineText(body)
                .font(.system(size: 13.5))
                .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.92))
                .lineSpacing(3.5)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

        case .codeBlock(let language, let code):
            MarkdownCodeBlockView(language: language, code: code)

        case .bulletList(let items):
            VStack(alignment: .leading, spacing: 5) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if let checked = item.checked {
                            Image(systemName: checked ? "checkmark.square.fill" : "square")
                                .font(.system(size: 12))
                                .foregroundStyle(checked ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.muted))
                        } else {
                            Text("•")
                                .font(.system(size: 13.5, weight: .semibold))
                                .foregroundStyle(Color(nsColor: SemanticColors.muted))
                        }
                        inlineText(item.text)
                            .font(.system(size: 13.5))
                            .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.92))
                            .lineSpacing(3)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(.leading, 4)

        case .orderedList(let items):
            VStack(alignment: .leading, spacing: 5) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(item.number).")
                            .font(.system(size: 13, weight: .medium, design: .monospaced))
                            .foregroundStyle(Color(nsColor: SemanticColors.muted))
                            .frame(minWidth: 18, alignment: .trailing)
                        inlineText(item.text)
                            .font(.system(size: 13.5))
                            .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.92))
                            .lineSpacing(3)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(.leading, 2)

        case .blockquote(let quote):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(Color(nsColor: SemanticColors.accent).opacity(0.65))
                    .frame(width: 3)
                inlineText(quote)
                    .font(.system(size: 13))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .lineSpacing(3)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            .padding(.vertical, 2)

        case .table(let headers, let rows):
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 0) {
                        ForEach(Array(headers.enumerated()), id: \.offset) { idx, header in
                            inlineText(header)
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(Color(nsColor: SemanticColors.text))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                                .frame(minWidth: 96, alignment: .leading)
                            if idx < headers.count - 1 {
                                Divider().opacity(0.25)
                            }
                        }
                    }
                    .background(Color(nsColor: SemanticColors.text).opacity(0.05))
                    Divider().opacity(0.3)
                    ForEach(Array(rows.enumerated()), id: \.offset) { rIdx, row in
                        HStack(spacing: 0) {
                            ForEach(Array(row.enumerated()), id: \.offset) { cIdx, cell in
                                inlineText(cell)
                                    .font(.system(size: 12.5))
                                    .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.88))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .frame(minWidth: 96, alignment: .leading)
                                    .textSelection(.enabled)
                                if cIdx < row.count - 1 {
                                    Divider().opacity(0.2)
                                }
                            }
                        }
                        if rIdx < rows.count - 1 {
                            Divider().opacity(0.18)
                        }
                    }
                }
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.025)))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color(nsColor: SemanticColors.text).opacity(0.12), lineWidth: 1))
            }

        case .thematicBreak:
            Divider().opacity(0.25).padding(.vertical, 4)
        }
    }

    private func docChips(_ docs: [(label: String, path: String)], onOpenFile: @escaping (String) -> Void) -> some View {
        HStack(spacing: 6) {
            ForEach(docs, id: \.path) { doc in
                Button {
                    onOpenFile(doc.path)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "doc.text")
                            .font(.system(size: 10, weight: .semibold))
                        Text(doc.label)
                            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                            .lineLimit(1)
                        Image(systemName: "arrow.up.right")
                            .font(.system(size: 9, weight: .semibold))
                            .opacity(0.7)
                    }
                    .foregroundStyle(Color(nsColor: SemanticColors.accent))
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(Color(nsColor: SemanticColors.accent).opacity(0.12))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .stroke(Color(nsColor: SemanticColors.accent).opacity(0.28), lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .help(doc.path)
            }
            Spacer(minLength: 0)
        }
        .padding(.top, 2)
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: return .system(size: 18, weight: .bold)
        case 2: return .system(size: 16, weight: .bold)
        case 3: return .system(size: 14.5, weight: .semibold)
        default: return .system(size: 13.5, weight: .semibold)
        }
    }

    private func inlineText(_ raw: String) -> Text {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        if var attr = try? AttributedString(markdown: raw, options: options) {
            for run in attr.runs where run.inlinePresentationIntent?.contains(.code) == true {
                attr[run.range].font = .system(size: 12.5, design: .monospaced)
            }
            return Text(attr)
        }
        return Text(raw)
    }
}

private struct MarkdownCodeBlockView: View {
    let language: String?
    let code: String
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(language?.isEmpty == false ? language! : "code")
                    .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                Spacer(minLength: 0)
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(code, forType: .string)
                    copied = true
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.4) { copied = false }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: copied ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 10, weight: .semibold))
                        Text(copied ? "Copied" : "Copy")
                            .font(.system(size: 10.5, weight: .medium))
                    }
                    .foregroundStyle(copied ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.muted))
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color(nsColor: SemanticColors.text).opacity(0.05))

            ScrollView(.horizontal, showsIndicators: false) {
                Text(code)
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.92))
                    .lineSpacing(2.5)
                    .textSelection(.enabled)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.035)))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color(nsColor: SemanticColors.text).opacity(0.11), lineWidth: 1))
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
