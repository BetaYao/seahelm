import AppKit
import Observation
import SwiftUI

/// Full-page First Mate conversation state layered on top of the shared
/// `IslandModel` (which owns live messages, cards, status, language, and draft).
@Observable
final class FirstMateChatModel {
    /// Older messages fetched via `CoreMessages.history(beforeSeq:)`.
    var olderMessages: [MessageEvent] = []
    var hasMoreHistory = true
    var isLoadingHistory = false
    /// Filter full-page view down to pending cards that need user attention.
    var onlyPendingTodos = false
    /// Mirrors whether the right-hand Docs Browser column is currently visible.
    var isDocsOpen = false
    /// Incremented to ask the composer to take focus and scroll to the bottom.
    private(set) var focusRequest = 0
    /// Incremented to scroll the timeline to the bottom.
    private(set) var scrollBottomRequest = 0

    var onOpenFile: ((String) -> Void)?
    var onToggleDocs: (() -> Void)?
    var onClose: (() -> Void)?
    var onLoadEarlier: (() -> Void)?

    func requestFocusAndScroll() {
        focusRequest += 1
        scrollBottomRequest += 1
    }

    func requestScrollToBottom() {
        scrollBottomRequest += 1
    }

    func resetHistory() {
        olderMessages = []
        hasMoreHistory = true
        isLoadingHistory = false
    }
}

/// Full-window First Mate conversation page (class-web style timeline +
/// block Markdown + expandable tool groups + inline cards + multi-line composer).
struct FirstMateChatView: View {
    @Bindable var island: IslandModel
    @Bindable var chat: FirstMateChatModel

    @State private var expandedToolGroups: Set<UInt64> = []
    @State private var expandedThinking: Set<String> = []
    @State private var expandedEvents: Set<String> = []
    @State private var menuItems: [(name: String, desc: String, trigger: Character)] = []
    @State private var menuSel = 0
    @State private var isDropTargeted = false

    private var isChinese: Bool { island.language.isChinese }

    private var mergedMessages: [MessageEvent] {
        FirstMateTimelineModel.mergeMessages(existing: chat.olderMessages, incoming: island.mateMessages)
    }

    private var allItems: [FirstMateChatItem] {
        FirstMateTimelineModel.build(
            from: mergedMessages,
            liveCards: island.orders,
            sourceLabels: island.liveCardSourceLabels,
            isBusy: island.mateBusy
        )
    }

    private var visibleItems: [FirstMateChatItem] {
        FirstMateTimelineModel.filtered(allItems, onlyPendingTodos: chat.onlyPendingTodos, liveCards: island.orders)
    }

    private var pendingActionableCount: Int {
        island.orders.filter { $0.needsUser }.count
    }

    var body: some View {
        VStack(spacing: 0) {
            statusBar
            Divider().opacity(0.25)

            if let warning = island.warning {
                warningBanner(warning.message)
                    .padding(.horizontal, 20)
                    .padding(.top, 10)
            }

            if let page = island.openPageCard {
                GeometryReader { geo in
                    IslandPageView(
                        card: page,
                        sourceLabel: island.liveCardSourceLabels[page.id] ?? "",
                        language: island.language,
                        height: max(260, geo.size.height - 20),
                        onBack: { island.closePage() },
                        onSkip: { island.dismissCard(page) },
                        onOption: { island.answerCard(page, optionText: $0) },
                        onEngage: { island.engagePage() }
                    )
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                }
            } else {
                timelineArea
            }

            Divider().opacity(0.22)
            composerArea
        }
        .background(Color(nsColor: SemanticColors.bg))
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
            handleFileDrop(providers)
        }
        .overlay {
            if isDropTargeted {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color(nsColor: SemanticColors.accent), style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                    .background(Color(nsColor: SemanticColors.accent).opacity(0.06))
                    .padding(8)
                    .allowsHitTesting(false)
            }
        }
        .onChange(of: pendingActionableCount) { _, count in
            if count == 0, chat.onlyPendingTodos { chat.onlyPendingTodos = false }
        }
        .accessibilityIdentifier("firstMate.chatView")
    }

    // MARK: - Top Status Strip

    private var statusBar: some View {
        HStack(spacing: 10) {
            Circle()
                .fill(toneColor)
                .frame(width: 7, height: 7)
            Text(island.mateActivity)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(toneColor)

            if !island.mateRunning {
                actionPill(
                    title: island.language.turnOn,
                    symbol: "power",
                    tint: Color(nsColor: SemanticColors.accent),
                    filled: true
                ) { island.turnOnFirstMate() }
            }

            if island.mateBusy {
                actionPill(
                    title: island.language.stop,
                    symbol: "stop.fill",
                    tint: Color(nsColor: SemanticColors.attention),
                    filled: false
                ) { island.stopFirstMate() }
            }

            Spacer(minLength: 8)

            if pendingActionableCount > 0 || chat.onlyPendingTodos {
                actionPill(
                    title: isChinese ? "待办 \(pendingActionableCount)" : "To-do \(pendingActionableCount)",
                    symbol: chat.onlyPendingTodos ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle",
                    tint: chat.onlyPendingTodos ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.waiting),
                    filled: chat.onlyPendingTodos
                ) { chat.onlyPendingTodos.toggle() }
                .accessibilityIdentifier("firstMate.chat.filter")
            }

            actionPill(
                title: isChinese ? "文档" : "Docs",
                symbol: "doc.text",
                tint: chat.isDocsOpen ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.muted),
                filled: chat.isDocsOpen
            ) { chat.onToggleDocs?() }
            .help(isChinese ? "展开或收起 First Mate 的 Markdown 文档栏" : "Toggle First Mate Markdown docs column")
            .accessibilityIdentifier("firstMate.chat.docs")

            Button {
                chat.onClose?()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .frame(width: 24, height: 24)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(isChinese ? "返回工作区 (⌘J)" : "Return to worktree (⌘J)")
            .accessibilityIdentifier("firstMate.chat.close")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(Color(nsColor: SemanticColors.panel).opacity(0.65))
    }

    private var toneColor: Color {
        switch island.mateTone {
        case .quiet: return Color(nsColor: SemanticColors.muted)
        case .watching: return Color(nsColor: SemanticColors.accent)
        case .working: return Color(nsColor: SemanticColors.running)
        case .wantsYou: return Color(nsColor: SemanticColors.waiting)
        }
    }

    private func actionPill(
        title: String,
        symbol: String,
        tint: Color,
        filled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Image(systemName: symbol)
                    .font(.system(size: 10, weight: .semibold))
                Text(title)
                    .font(.system(size: 11, weight: .semibold))
            }
            .foregroundStyle(filled ? Color.black.opacity(0.88) : tint)
            .padding(.horizontal, 9)
            .padding(.vertical, 4)
            .background(Capsule().fill(filled ? tint : tint.opacity(0.14)))
            .overlay(Capsule().stroke(tint.opacity(filled ? 0 : 0.25), lineWidth: 0.8))
        }
        .buttonStyle(.plain)
    }

    // MARK: - Timeline

    private var timelineArea: some View {
        ScrollViewReader { proxy in
            ScrollView(.vertical) {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if chat.hasMoreHistory && !mergedMessages.isEmpty && !chat.onlyPendingTodos {
                        loadEarlierRow
                    }

                    if visibleItems.isEmpty {
                        emptyState
                    } else {
                        ForEach(Array(visibleItems.enumerated()), id: \.element.id) { index, item in
                            rowView(item)
                                .id(item.id)
                                .padding(.top, index > 0 && item.isSectionStart ? 8 : 0)
                        }
                    }

                    Color.clear.frame(height: 6).id("first-mate-bottom")
                }
                .padding(.horizontal, 24)
                .padding(.vertical, 16)
                .frame(maxWidth: 780, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .center)
            }
            .defaultScrollAnchor(.bottom)
            .onChange(of: chat.scrollBottomRequest) { _, _ in
                DispatchQueue.main.async {
                    withAnimation(.easeOut(duration: 0.16)) {
                        proxy.scrollTo("first-mate-bottom", anchor: .bottom)
                    }
                }
            }
            .onChange(of: island.mateMessages.last?.seq) { oldSeq, newSeq in
                guard newSeq != nil, newSeq != oldSeq else { return }
                DispatchQueue.main.async {
                    withAnimation(.easeOut(duration: 0.16)) {
                        proxy.scrollTo("first-mate-bottom", anchor: .bottom)
                    }
                }
            }
        }
    }

    private var loadEarlierRow: some View {
        HStack {
            Spacer(minLength: 0)
            if chat.isLoadingHistory {
                ProgressView()
                    .controlSize(.small)
                    .padding(.vertical, 4)
            } else {
                Button {
                    chat.onLoadEarlier?()
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "arrow.up.circle")
                            .font(.system(size: 11))
                        Text(isChinese ? "加载更早消息" : "Load earlier messages")
                            .font(.system(size: 11.5, weight: .medium))
                    }
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 5)
                    .background(Capsule().fill(Color(nsColor: SemanticColors.text).opacity(0.05)))
                }
                .buttonStyle(.plain)
            }
            Spacer(minLength: 0)
        }
        .padding(.bottom, 4)
    }

    private var emptyState: some View {
        VStack(spacing: 12) {
            Image(systemName: "steeringwheel")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(Color(nsColor: SemanticColors.accent).opacity(0.8))
            Text(
                chat.onlyPendingTodos
                    ? (isChinese ? "当前没有待处理的卡片" : "No pending cards right now")
                    : (island.mateRunning
                        ? (isChinese ? "和 First Mate 聊聊跨项目想法、拆解任务，或让它整理文档。" : "Chat with First Mate to coordinate tasks across repos or draft Markdown plans.")
                        : island.language.firstMateOff)
            )
            .font(.system(size: 13))
            .foregroundStyle(Color(nsColor: SemanticColors.muted))
            .multilineTextAlignment(.center)
            .frame(maxWidth: 420)
            if !island.mateRunning {
                actionPill(
                    title: island.language.turnOn,
                    symbol: "power",
                    tint: Color(nsColor: SemanticColors.accent),
                    filled: true
                ) { island.turnOnFirstMate() }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 64)
    }

    // MARK: - Timeline Rows

    @ViewBuilder
    private func rowView(_ item: FirstMateChatItem) -> some View {
        switch item.kind {
        case .user(let text):
            HStack(alignment: .bottom, spacing: 8) {
                Spacer(minLength: 64)
                VStack(alignment: .trailing, spacing: 3) {
                    Text(text)
                        .font(.system(size: 13.5))
                        .foregroundStyle(Color(nsColor: SemanticColors.text))
                        .lineSpacing(3)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .background(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(Color(nsColor: SemanticColors.accent).opacity(0.18))
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .stroke(Color(nsColor: SemanticColors.accent).opacity(0.28), lineWidth: 1)
                        )
                        .textSelection(.enabled)
                    timestampLabel(item.ts)
                }
            }

        case .assistant(let text):
            VStack(alignment: .leading, spacing: 4) {
                MarkdownBlocksView(text: text, onOpenFile: chat.onOpenFile)
                    .frame(maxWidth: .infinity, alignment: .leading)
                timestampLabel(item.ts)
            }
            .padding(.vertical, 2)

        case .toolGroup(let group):
            toolGroupRow(group)

        case .thinking(let text):
            thinkingRow(id: item.id, text: text)

        case .note(let text):
            HStack(spacing: 6) {
                Image(systemName: "info.circle")
                    .font(.system(size: 10))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                Text(text == "Stopped with an error" ? island.language.stoppedWithError : text)
                    .font(.system(size: 12))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .textSelection(.enabled)
            }
            .padding(.vertical, 2)

        case .brief(let text):
            briefBlock(text)

        case .decision(let options):
            decisionRow(options)

        case .event(let headline, let full, let style):
            eventRow(id: item.id, ts: item.ts, headline: headline, full: full, style: style)

        case .card(let entry):
            cardRow(entry)
        }
    }

    @ViewBuilder
    private func toolGroupRow(_ group: FirstMateToolGroup) -> some View {
        let isOpen = expandedToolGroups.contains(group.key)
        let accent: Color = group.isError
            ? Color(nsColor: SemanticColors.danger)
            : Color(nsColor: SemanticColors.muted)

        VStack(alignment: .leading, spacing: 4) {
            if !group.isFoldable, let call = group.calls.first {
                // Single tool call: render inline on one clean line (seahelm-web style).
                HStack(spacing: 6) {
                    if group.isLive {
                        ProgressView().controlSize(.mini).scaleEffect(0.75).frame(width: 12, height: 12)
                    } else {
                        Image(systemName: call.isError ? "exclamationmark.triangle.fill" : "wrench.adjustable")
                            .font(.system(size: 10))
                            .foregroundStyle(accent)
                    }
                    Text(call.tool)
                        .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(accent)
                    if !call.meaningfulDetail.isEmpty {
                        Text(call.meaningfulDetail)
                            .font(.system(size: 11.5, design: .monospaced))
                            .foregroundStyle(accent.opacity(0.85))
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    if call.count > 1 {
                        Text("×\(call.count)")
                            .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(accent.opacity(0.75))
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.035)))
            } else {
                // 2+ consecutive calls: foldable disclosure group.
                Button {
                    withAnimation(.easeInOut(duration: 0.14)) {
                        if isOpen { expandedToolGroups.remove(group.key) }
                        else { expandedToolGroups.insert(group.key) }
                    }
                } label: {
                    HStack(spacing: 6) {
                        if group.isLive {
                            ProgressView().controlSize(.mini).scaleEffect(0.75).frame(width: 12, height: 12)
                        } else {
                            Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                                .font(.system(size: 9, weight: .bold))
                                .foregroundStyle(accent)
                                .frame(width: 10)
                        }
                        Text(group.uniformTool ?? (isChinese ? "工具" : "Tools"))
                            .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                            .foregroundStyle(accent)
                        Text("×\(group.totalCount)")
                            .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(accent.opacity(0.8))
                        if !group.latestDetailSummary.isEmpty {
                            Text("· \(group.latestDetailSummary)")
                                .font(.system(size: 11.5, design: .monospaced))
                                .foregroundStyle(accent.opacity(0.75))
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(group.isError
                                  ? Color(nsColor: SemanticColors.danger).opacity(0.1)
                                  : Color(nsColor: SemanticColors.text).opacity(0.035))
                    )
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if isOpen {
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(group.calls) { call in
                            HStack(alignment: .top, spacing: 8) {
                                Text(call.tool)
                                    .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(call.isError ? Color(nsColor: SemanticColors.danger) : Color(nsColor: SemanticColors.text).opacity(0.8))
                                    .frame(minWidth: 54, alignment: .leading)
                                Text(call.meaningfulDetail.isEmpty ? "—" : call.meaningfulDetail)
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                                    .lineLimit(3)
                                    .textSelection(.enabled)
                                Spacer(minLength: 0)
                                if call.count > 1 {
                                    Text("×\(call.count)")
                                        .font(.system(size: 10, design: .monospaced))
                                        .foregroundStyle(Color(nsColor: SemanticColors.muted))
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.025)))
                    .padding(.leading, 12)
                }
            }
        }
    }

    private func thinkingRow(id: String, text: String) -> some View {
        let open = expandedThinking.contains(id)
        return VStack(alignment: .leading, spacing: 4) {
            Button {
                withAnimation(.easeInOut(duration: 0.14)) {
                    if open { expandedThinking.remove(id) } else { expandedThinking.insert(id) }
                }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: open ? "chevron.down" : "chevron.right")
                        .font(.system(size: 8.5, weight: .bold))
                    Text(isChinese ? "思考过程" : "Thinking")
                        .font(.system(size: 11, weight: .medium))
                    if !open {
                        Text("· \(text.replacingOccurrences(of: "\n", with: " "))")
                            .font(.system(size: 11).italic())
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    Spacer(minLength: 0)
                }
                .foregroundStyle(Color(nsColor: SemanticColors.muted).opacity(0.8))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if open {
                Text(text)
                    .font(.system(size: 12).italic())
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .lineSpacing(2.5)
                    .textSelection(.enabled)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.03)))
            }
        }
    }

    private func eventRow(id: String, ts: Date, headline: String, full: String, style: FirstMateEventText.Style) -> some View {
        let open = expandedEvents.contains(id)
        let look = OpenedSurfaceView.look(style)
        return VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(.easeInOut(duration: 0.14)) {
                    if open { expandedEvents.remove(id) } else { expandedEvents.insert(id) }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: look.symbol)
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(look.color)
                        .frame(width: 20, height: 20)
                        .background(Circle().fill(look.color.opacity(0.16)))
                    Text(headline)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.88))
                        .lineLimit(1)
                    Spacer(minLength: 6)
                    Text(OpenedSurfaceView.time(ts))
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    Image(systemName: "chevron.down")
                        .font(.system(size: 8, weight: .bold))
                        .foregroundStyle(Color(nsColor: SemanticColors.muted))
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.03)))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if open {
                Text(full)
                    .font(.system(size: 11.5, design: .monospaced))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
                    .lineSpacing(2)
                    .textSelection(.enabled)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.04)))
            }
        }
    }

    private func briefBlock(_ text: String) -> some View {
        let lines = text.components(separatedBy: "\n")
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "sun.horizon.fill")
                    .font(.system(size: 11))
                    .foregroundStyle(Color(nsColor: SemanticColors.accent))
                Text(lines.first ?? "")
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(Color(nsColor: SemanticColors.text))
            }
            ForEach(Array(lines.dropFirst().enumerated()), id: \.offset) { _, line in
                if !line.trimmingCharacters(in: .whitespaces).isEmpty {
                    Text(line)
                        .font(.system(size: 12.5))
                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.82))
                        .lineSpacing(2)
                        .textSelection(.enabled)
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color(nsColor: SemanticColors.accent).opacity(0.07)))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color(nsColor: SemanticColors.accent).opacity(0.22), lineWidth: 1))
    }

    @ViewBuilder
    private func cardRow(_ entry: CardTimelineEntry) -> some View {
        let liveCard = island.orders.first { $0.id == entry.id }
        let state = entry.effectiveState(liveCard: liveCard)
        if state == .pending, let liveCard {
            let worktreeName = WorktreeRef.name(branch: liveCard.branch, path: liveCard.worktreePath)
            let sourceLabel = island.liveCardSourceLabels[entry.id]
                ?? (entry.sourceLabel.isEmpty
                    ? (liveCard.paneSessionKey == FirstMatePane.sessionName || liveCard.isFirstMates
                        ? FirstMatePane.project
                        : (worktreeName.isEmpty ? liveCard.project : worktreeName))
                    : entry.sourceLabel)
            FirstMateInlineCardView(
                card: liveCard,
                language: island.language,
                sourceLabel: sourceLabel,
                onOption: { island.answerCard(liveCard, optionText: $0) },
                onDismiss: { island.dismissCard(liveCard) },
                onReveal: { island.revealCard(liveCard) },
                onOpenPage: { island.openPage(liveCard) }
            )
        } else {
            Text(OpenedSurfaceView.cardSummary(entry, state: state, isChinese: isChinese))
                .font(.system(size: 11.5, weight: state == .answered ? .medium : .regular))
                .foregroundStyle(Color(nsColor: SemanticColors.muted).opacity(state == .answered ? 0.95 : 0.7))
                .padding(.vertical, 2)
        }
    }

    @ViewBuilder
    private func decisionRow(_ options: [String]) -> some View {
        let card = island.orders.first { $0.paneSessionKey == FirstMatePane.sessionName && $0.options == options }
        HStack(spacing: 8) {
            ForEach(Array(options.enumerated()), id: \.offset) { index, option in
                let live = card != nil
                let primary = live && index == 0
                Button {
                    guard let card else { return }
                    let label = card.labels.indices.contains(index) ? card.labels[index] : option
                    island.answerCard(card, optionText: label)
                } label: {
                    Text(option)
                        .font(.system(size: 12, weight: primary ? .semibold : .medium))
                        .foregroundStyle(primary ? Color.black.opacity(0.88) : Color(nsColor: SemanticColors.text).opacity(live ? 0.92 : 0.45))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(Capsule().fill(primary ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.text).opacity(live ? 0.08 : 0)))
                        .overlay(Capsule().stroke(Color(nsColor: SemanticColors.text).opacity(live ? 0.14 : 0.1), lineWidth: 1))
                }
                .buttonStyle(.plain)
                .disabled(!live)
            }
            Spacer(minLength: 0)
        }
        .padding(.top, 2)
    }

    private func timestampLabel(_ date: Date) -> some View {
        let text = OpenedSurfaceView.time(date)
        return Group {
            if !text.isEmpty {
                Text(text)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted).opacity(0.65))
            }
        }
    }

    private func warningBanner(_ text: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.orange)
            Text(text)
                .font(.system(size: 12))
                .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.9))
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.orange.opacity(0.12))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color.orange.opacity(0.35), lineWidth: 1))
        )
    }

    // MARK: - Composer

    private var composerArea: some View {
        VStack(spacing: 8) {
            if !menuItems.isEmpty {
                autocompleteMenu
            }
            if let reply = island.commandReply {
                commandReplyBox(reply)
            }
            if let error = island.sendError {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.circle.fill")
                        .font(.system(size: 11))
                        .foregroundStyle(.orange)
                    Text(error)
                        .font(.system(size: 11.5))
                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.8))
                    Spacer(minLength: 0)
                    Button(island.language.retry) { send() }
                        .buttonStyle(.plain)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(Color(nsColor: SemanticColors.accent))
                }
            }

            VStack(spacing: 6) {
                FirstMateComposerTextView(
                    text: $island.draft,
                    placeholder: isChinese
                        ? "发消息给 First Mate（输入 / 命令，@ 仓库或文档，# 窗格）…"
                        : "Message First Mate (/ command, @ repo or doc, # pane)…",
                    focusRequest: chat.focusRequest,
                    onSubmit: {
                        if acceptMenuSelection() { return }
                        send()
                    },
                    onMoveSelection: { delta in
                        guard !menuItems.isEmpty else { return false }
                        menuSel = max(0, min(menuItems.count - 1, menuSel + delta))
                        return true
                    },
                    onAcceptCompletion: {
                        acceptMenuSelection()
                    },
                    onEscape: {
                        if !menuItems.isEmpty {
                            menuItems = []
                            return true
                        }
                        return false
                    }
                )
                .frame(minHeight: 36, maxHeight: 140)
                .onChange(of: island.draft) { _, newValue in
                    refreshMenu(for: newValue)
                }

                HStack(spacing: 8) {
                    Button {
                        pickFilesToInsert()
                    } label: {
                        Image(systemName: "paperclip")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Color(nsColor: SemanticColors.muted))
                            .frame(width: 24, height: 24)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(isChinese ? "插入文件路径" : "Insert file path")

                    Text(isChinese ? "Enter 发送 · Shift+Enter 换行" : "Enter to send · Shift+Enter for newline")
                        .font(.system(size: 10.5))
                        .foregroundStyle(Color(nsColor: SemanticColors.muted).opacity(0.75))

                    Spacer(minLength: 0)

                    if island.mateBusy {
                        Button {
                            island.stopFirstMate()
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "stop.fill").font(.system(size: 9))
                                Text(island.language.stop).font(.system(size: 11.5, weight: .semibold))
                            }
                            .foregroundStyle(Color(nsColor: SemanticColors.text))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(Capsule().fill(Color(nsColor: SemanticColors.text).opacity(0.1)))
                        }
                        .buttonStyle(.plain)
                    }

                    let canSend = !island.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    Button {
                        send()
                    } label: {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(canSend ? Color.black.opacity(0.88) : Color(nsColor: SemanticColors.muted))
                            .frame(width: 26, height: 26)
                            .background(Circle().fill(canSend ? Color(nsColor: SemanticColors.accent) : Color(nsColor: SemanticColors.text).opacity(0.08)))
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                    .accessibilityIdentifier("firstMate.chat.send")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(Color(nsColor: SemanticColors.panel))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color(nsColor: SemanticColors.line).opacity(0.55), lineWidth: 1)
            )
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 12)
        .frame(maxWidth: 828)
        .frame(maxWidth: .infinity)
    }

    private func commandReplyBox(_ reply: IslandCommandReply) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: reply.isError ? "exclamationmark.circle.fill" : "terminal")
                .font(.system(size: 11))
                .foregroundStyle(reply.isError ? Color.orange : Color(nsColor: SemanticColors.muted))
                .padding(.top, 2)
            ScrollView {
                MarkdownBlocksView(text: reply.text, onOpenFile: chat.onOpenFile)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 180)
            Button {
                island.commandReply = nil
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
            }
            .buttonStyle(.plain)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color(nsColor: SemanticColors.panel)))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).stroke(Color(nsColor: SemanticColors.line).opacity(0.4), lineWidth: 1))
    }

    private var autocompleteMenu: some View {
        VStack(spacing: 2) {
            ForEach(Array(menuItems.enumerated()), id: \.offset) { index, item in
                HStack(spacing: 8) {
                    Text(String(item.trigger))
                        .font(.system(size: 11, weight: .bold, design: .monospaced))
                        .foregroundStyle(Color(nsColor: SemanticColors.accent))
                    Text(item.name)
                        .font(.system(size: 12, weight: .medium, design: .monospaced))
                        .foregroundStyle(Color(nsColor: SemanticColors.text))
                    Text(item.desc)
                        .font(.system(size: 11.5))
                        .foregroundStyle(Color(nsColor: SemanticColors.muted))
                        .lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(index == menuSel ? Color(nsColor: SemanticColors.accent).opacity(0.16) : Color.clear)
                )
                .contentShape(Rectangle())
                .onTapGesture {
                    menuSel = index
                    _ = acceptMenuSelection()
                }
                .onHover { inside in
                    if inside { menuSel = index }
                }
            }
        }
        .padding(5)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color(nsColor: SemanticColors.panel)))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color(nsColor: SemanticColors.line).opacity(0.5), lineWidth: 1))
    }

    // MARK: - Actions & Autocomplete

    private func send() {
        let text = island.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        if island.onSendToFirstMate?(text) == true {
            island.draft = ""
            island.sendError = nil
            island.didSendMessage()
            chat.onlyPendingTodos = false
            chat.requestScrollToBottom()
        } else {
            island.sendError = text.hasPrefix("/") ? island.language.commandFailed : island.language.sendFailed
        }
    }

    private func trailingToken(_ text: String) -> (trigger: Character, query: String, token: String)? {
        var token = ""
        var idx = text.endIndex
        while idx > text.startIndex {
            let prev = text.index(before: idx)
            let ch = text[prev]
            if ch == " " || ch == "\n" || ch == "\t" { break }
            token = String(ch) + token
            idx = prev
        }
        guard let first = token.first, "/@#".contains(first) else { return nil }
        return (first, String(token.dropFirst()).lowercased(), token)
    }

    private func refreshMenu(for text: String) {
        guard let (trigger, query, _) = trailingToken(text) else {
            menuItems = []
            menuSel = 0
            return
        }
        var results: [(name: String, desc: String, trigger: Character)] = []
        if let base = island.commandMenuProvider?(trigger, query) {
            results.append(contentsOf: base.map { ($0.name, $0.desc, trigger) })
        }
        // For `@`, also offer Markdown docs inside First Mate's directory.
        if trigger == "@" {
            let docTag = isChinese ? "First Mate 文档" : "First Mate doc"
            for doc in FirstMateMarkdownFiles.list() {
                if query.isEmpty || doc.lowercased().contains(query) {
                    results.append((doc, docTag, "@"))
                }
            }
        }
        menuItems = Array(results.prefix(8))
        menuSel = min(menuSel, max(0, menuItems.count - 1))
    }

    @discardableResult
    private func acceptMenuSelection() -> Bool {
        guard menuItems.indices.contains(menuSel),
              let (trigger, _, token) = trailingToken(island.draft) else { return false }
        let name = menuItems[menuSel].name
        let prefix = String(island.draft.dropLast(token.count))
        let replacement = (trigger == "@" && (name.hasSuffix(".md") || name.hasSuffix(".markdown")))
            ? name + " "
            : String(trigger) + name + " "
        island.draft = prefix + replacement
        menuItems = []
        menuSel = 0
        return true
    }

    private func pickFilesToInsert() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.directoryURL = URL(fileURLWithPath: FirstMatePane.directory)
        guard panel.runModal() == .OK else { return }
        insertFilePaths(panel.urls.map(\.path))
    }

    private func handleFileDrop(_ providers: [NSItemProvider]) -> Bool {
        let fileProviders = providers.filter { $0.hasItemConformingToTypeIdentifier("public.file-url") }
        guard !fileProviders.isEmpty else { return false }
        for provider in fileProviders {
            provider.loadItem(forTypeIdentifier: "public.file-url", options: nil) { item, _ in
                let url: URL?
                if let data = item as? Data {
                    url = URL(dataRepresentation: data, relativeTo: nil)
                } else {
                    url = item as? URL
                }
                guard let path = url?.path else { return }
                DispatchQueue.main.async { insertFilePaths([path]) }
            }
        }
        return true
    }

    private func insertFilePaths(_ paths: [String]) {
        guard !paths.isEmpty else { return }
        let prefix = FirstMatePane.directory.hasSuffix("/") ? FirstMatePane.directory : FirstMatePane.directory + "/"
        let formatted = paths.map { p in
            p.hasPrefix(prefix) ? String(p.dropFirst(prefix.count)) : p
        }.joined(separator: " ")
        if island.draft.isEmpty || island.draft.hasSuffix(" ") || island.draft.hasSuffix("\n") {
            island.draft += formatted + " "
        } else {
            island.draft += " " + formatted + " "
        }
        chat.requestFocusAndScroll()
    }
}

// MARK: - Inline Pending Card View (Full-Page)

private struct FirstMateInlineCardView: View {
    let card: Card
    let language: IslandLanguage
    let sourceLabel: String
    let onOption: (String) -> Void
    let onDismiss: () -> Void
    let onReveal: () -> Void
    let onOpenPage: () -> Void

    private var isSuggestion: Bool { card.kind == .suggestion }
    private var icon: String {
        if card.kind == .page { return "macwindow" }
        return card.isAgentQuestion ? "questionmark.circle.fill" : "lightbulb.fill"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: icon)
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(isSuggestion ? Color(nsColor: SemanticColors.muted) : Color(nsColor: SemanticColors.waiting))
                    Text(sourceLabel.isEmpty ? card.project : sourceLabel)
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.86))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Capsule().fill(Color(nsColor: SemanticColors.accent).opacity(isSuggestion ? 0.08 : 0.16)))
                }
                Spacer(minLength: 0)
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(Color(nsColor: SemanticColors.muted))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }

            if card.isAgentQuestion, !card.header.isEmpty {
                Text(card.header)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Color(nsColor: SemanticColors.muted))
            }

            if !card.message.isEmpty {
                Text(card.message)
                    .font(.system(size: 13))
                    .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.92))
                    .lineSpacing(2.5)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }

            if card.kind == .page {
                Button(action: onOpenPage) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 10, weight: .bold))
                        Text(language.isChinese ? "打开页面" : "Open page").font(.system(size: 12, weight: .semibold))
                    }
                    .foregroundStyle(Color.black.opacity(0.88))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .background(Capsule().fill(Color(nsColor: SemanticColors.accent)))
                }
                .buttonStyle(.plain)
            }

            if !card.labels.isEmpty {
                if isSuggestion {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(Array(card.labels.enumerated()), id: \.offset) { _, option in
                                Button {
                                    onOption(option)
                                } label: {
                                    Text(option)
                                        .font(.system(size: 11.5, weight: .medium))
                                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.9))
                                        .padding(.horizontal, 11)
                                        .padding(.vertical, 6)
                                        .background(Capsule().fill(Color(nsColor: SemanticColors.text).opacity(0.06)))
                                        .overlay(Capsule().stroke(Color(nsColor: SemanticColors.line).opacity(0.45), lineWidth: 1))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                } else {
                    VStack(spacing: 6) {
                        ForEach(Array(card.labels.enumerated()), id: \.offset) { index, option in
                            let detail = card.detail(forLabelAt: index)
                            Button {
                                onOption(option)
                            } label: {
                                HStack(alignment: .top, spacing: 10) {
                                    Text("\(index + 1)")
                                        .font(.system(size: 10.5, weight: .bold, design: .monospaced))
                                        .foregroundStyle(Color(nsColor: SemanticColors.text).opacity(0.8))
                                        .frame(width: 20, height: 20)
                                        .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.1)))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(option)
                                            .font(.system(size: 12.5, weight: .medium))
                                            .foregroundStyle(Color(nsColor: SemanticColors.text))
                                            .multilineTextAlignment(.leading)
                                        if !detail.isEmpty {
                                            Text(detail)
                                                .font(.system(size: 11.5))
                                                .foregroundStyle(Color(nsColor: SemanticColors.muted))
                                                .multilineTextAlignment(.leading)
                                        }
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 11)
                                .padding(.vertical, 8)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color(nsColor: SemanticColors.text).opacity(0.06)))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(isSuggestion ? Color(nsColor: SemanticColors.panel) : Color(nsColor: SemanticColors.accent).opacity(0.08))
                .overlay(alignment: .leading) {
                    if !isSuggestion {
                        UnevenRoundedRectangle(topLeadingRadius: 12, bottomLeadingRadius: 12)
                            .fill(Color(nsColor: SemanticColors.accent))
                            .frame(width: 3)
                    }
                }
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(
                            isSuggestion ? Color(nsColor: SemanticColors.line).opacity(0.45) : Color(nsColor: SemanticColors.accent).opacity(0.35),
                            lineWidth: 1
                        )
                )
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onTapGesture { onReveal() }
    }
}

// MARK: - Multi-line IME-safe AppKit Composer

private struct FirstMateComposerTextView: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let focusRequest: Int
    let onSubmit: () -> Void
    let onMoveSelection: (Int) -> Bool
    let onAcceptCompletion: () -> Bool
    let onEscape: () -> Bool

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.hasVerticalScroller = true
        scroll.scrollerStyle = .overlay
        scroll.autohidesScrollers = true

        let textView = ComposerNSTextView()
        textView.delegate = context.coordinator
        textView.composerCoordinator = context.coordinator
        textView.drawsBackground = false
        textView.isRichText = false
        textView.importsGraphics = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.font = NSFont.systemFont(ofSize: 13.5)
        textView.textColor = SemanticColors.text
        textView.insertionPointColor = SemanticColors.accent
        textView.textContainerInset = NSSize(width: 2, height: 6)
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.textContainer?.widthTracksTextView = true
        textView.textContainer?.lineFragmentPadding = 2
        textView.placeholder = placeholder
        textView.string = text

        scroll.documentView = textView
        context.coordinator.textView = textView
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let textView = context.coordinator.textView else { return }
        textView.placeholder = placeholder
        if textView.string != text, !textView.hasMarkedText() {
            textView.string = text
            textView.needsDisplay = true
        }
        if context.coordinator.lastFocusRequest != focusRequest {
            context.coordinator.lastFocusRequest = focusRequest
            DispatchQueue.main.async {
                textView.window?.makeFirstResponder(textView)
            }
        }
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: FirstMateComposerTextView
        weak var textView: ComposerNSTextView?
        var lastFocusRequest = -1

        init(parent: FirstMateComposerTextView) {
            self.parent = parent
        }

        func textDidChange(_ notification: Notification) {
            guard let tv = textView, !tv.hasMarkedText() else { return }
            if parent.text != tv.string {
                parent.text = tv.string
            }
            tv.needsDisplay = true
        }

        func textView(_ textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            // Let IME commit marked text before handling Enter / Arrows / Esc.
            if textView.hasMarkedText() { return false }

            if commandSelector == #selector(NSResponder.insertNewline(_:)) {
                let flags = NSApp.currentEvent?.modifierFlags ?? []
                if flags.contains(.shift) || flags.contains(.option) {
                    return false
                }
                parent.onSubmit()
                return true
            }
            if commandSelector == #selector(NSResponder.moveUp(_:)) {
                return parent.onMoveSelection(-1)
            }
            if commandSelector == #selector(NSResponder.moveDown(_:)) {
                return parent.onMoveSelection(1)
            }
            if commandSelector == #selector(NSResponder.insertTab(_:)) {
                return parent.onAcceptCompletion()
            }
            if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
                return parent.onEscape()
            }
            return false
        }
    }

    final class ComposerNSTextView: NSTextView {
        weak var composerCoordinator: Coordinator?
        var placeholder: String = "" {
            didSet { if oldValue != placeholder { needsDisplay = true } }
        }

        override func draw(_ dirtyRect: NSRect) {
            super.draw(dirtyRect)
            guard string.isEmpty, !placeholder.isEmpty else { return }
            let attrs: [NSAttributedString.Key: Any] = [
                .font: font ?? NSFont.systemFont(ofSize: 13.5),
                .foregroundColor: SemanticColors.muted.withAlphaComponent(0.7),
            ]
            let inset = textContainerInset
            let pad = textContainer?.lineFragmentPadding ?? 0
            let rect = NSRect(
                x: inset.width + pad,
                y: inset.height,
                width: max(0, bounds.width - (inset.width + pad) * 2),
                height: max(0, bounds.height - inset.height * 2)
            )
            placeholder.draw(in: rect, withAttributes: attrs)
        }
    }
}
