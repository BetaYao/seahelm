import AppKit
import Observation
import SwiftUI

/// Island palette — keyed to the product's cyan accent (#1FC8DA) so the
/// floating panel reads as part of the app, not a generic black overlay.
enum IslandStyle {
    static let accent = Color(red: 0x1f / 255, green: 0xc8 / 255, blue: 0xda / 255)
    /// Near-black with a cyan cast for the pill/panel surface.
    static let background = Color(red: 0.016, green: 0.055, blue: 0.066)
}

enum IslandCardOptionStyle: Equatable {
    case compactChips
    case fullWidthRows

    static func forKind(_ kind: Card.Kind) -> IslandCardOptionStyle {
        kind == .suggestion ? .compactChips : .fullWidthRows
    }
}

/// One row in the island — a worktree's aggregated agent state.
struct IslandAgentRow: Identifiable, Equatable {
    let id: String // worktreePath
    let project: String
    let branch: String
    let status: AgentStatus
    let message: String
    /// Task description entered at worktree-creation time.
    let title: String
    /// The worktree's colour from the fleet row menu, drawn as the row's left
    /// bar. Status is shown on the right, so the bar is free to carry it.
    var label: SessionLabel? = nil

    /// Running / waiting / error get a chip + activity line; idle stays quiet.
    var needsAttention: Bool {
        switch status {
        case .running, .waiting, .error: return true
        case .idle, .exited, .unknown: return false
        }
    }
}

/// Repo (= project) bucket for the opened island list.
struct IslandProjectGroup: Identifiable, Equatable {
    let id: String // project name
    let project: String
    let rows: [IslandAgentRow]
}

enum IslandState: Equatable {
    case closed
    case opened
    case popping // brief attention pop of the closed pill
}

enum IslandOpenReason: Equatable {
    case hover
    case click
    case event // a suggestion forced the island open
}

/// Observable state driving the island's SwiftUI content. All mutation on main.
/// A `/command`'s reply as the island shows it under the composer.
struct IslandCommandReply: Equatable {
    let text: String
    let isError: Bool
}

@Observable
final class IslandModel {
    static let hoverOpenDelay: TimeInterval = 0.35
    static let popDuration: TimeInterval = 1.4

    var state: IslandState = .closed
    var openReason: IslandOpenReason?
    /// Filter the single timeline down to active cards and suggestions.
    var isFilteringTimeline = false
    var language: IslandLanguage = .english

    var rows: [IslandAgentRow] = []
    /// Claude/Codex rate-limit readouts, refreshed by `UsageSummaryStore`.
    /// Rendered in full in the opened header; the closed pill rotates through
    /// them one window at a time.
    private(set) var usageReadouts: [UsageReadout] = []
    /// Index into `pillFrames` — advanced by the rotation timer.
    private(set) var pillUsageIndex = 0
    /// Live cards, newest first. Also supplies the closed pill's unchanged
    /// count and the authority for buttons on pending timeline cards.
    var orders: [Card] = [] {
        didSet {
            if oldValue != orders { timelineRevision &+= 1 }
            if isFilteringTimeline, pendingCardCount == 0 { isFilteringTimeline = false }
            // A page that went (closed by its agent, skipped elsewhere)
            // hands the surface back to the timeline.
            if let id = openPageCardID, !orders.contains(where: { $0.id == id }) { openPageCardID = nil }
        }
    }
    /// The page card shown in place of the timeline, if any.
    private(set) var openPageCardID: String?
    var openPageCard: Card? {
        guard let id = openPageCardID else { return nil }
        return orders.first { $0.id == id && $0.kind == .page }
    }
    /// Labels for live cards that have not reached First Mate's durable
    /// timeline yet, keyed by the core's card id.
    var liveCardSourceLabels: [String: String] = [:] {
        didSet {
            if oldValue != liveCardSourceLabels { timelineRevision &+= 1 }
        }
    }

    /// Todos are pending suggestion cards that need the user — those its
    /// agent marked `[waiting]`; questions and approvals stay in
    /// the conversation but are not part of this count or its filter.
    var pendingCardCount: Int { orders.filter { $0.kind == .suggestion && $0.needsUser }.count }
    var shouldShowTimelineFilter: Bool { pendingCardCount > 0 || isFilteringTimeline }

    // MARK: First Mate's conversation

    /// First Mate's timeline (the core's, or the app's own while it runs
    /// First Mate), oldest first. Refreshed while the island is opened.
    var mateMessages: [MessageEvent] = [] {
        didSet {
            if oldValue != mateMessages { timelineRevision &+= 1 }
        }
    }
    /// Revision for the immutable timeline build inputs. Scroll geometry and
    /// presentation-only changes do not advance it.
    private(set) var timelineRevision = 0
    /// "watching", "working"… and its tone, from the coordinator.
    var mateActivity: String = "off"
    var mateTone: FirstMateStateText.Tone = .quiet
    var mateRunning = false
    /// A turn is under way: the conversation offers Stop.
    var mateBusy = false
    /// What is being typed for First Mate; kept across closes.
    var draft = ""
    /// The last send that did not reach First Mate; the draft is kept for a retry.
    var sendError: String?
    /// What the core answered the last `/command` typed here (`/notes @repo`,
    /// `/status`, `/help` …): the island is the only place it can be read.
    var commandReply: IslandCommandReply?
    /// Say this to First Mate (a `/command` runs as one). False when it did not go.
    var onSendToFirstMate: ((String) -> Bool)?
    /// Stop First Mate's turn (Esc into its session).
    var onInterruptFirstMate: (() -> Void)?
    var onTurnOnFirstMate: (() -> Void)?
    /// Open First Mate's full conversation page in the main window.
    var onOpenFullPage: (() -> Void)?
    /// What is wrong that the user has to hear (`IslandWarning`): the core not
    /// answering, or the control channel held by another instance.
    var warning: IslandWarning?

    /// The cards the island draws, newest first.
    static func newestSuggestions(from cards: [Card]) -> [Card] {
        Array(cards.reversed())
    }

    /// Whether newly-arrived cards are worth opening the island for: one with
    /// nothing to decide is a notice and waits to be found.
    static func shouldOpen(for fresh: [Card]) -> Bool {
        fresh.contains(where: isActionable)
    }

    /// A card with something to decide: options to tap, a page to use, or a
    /// suggestion its agent marked `[waiting]`.
    static func isActionable(_ card: Card) -> Bool {
        card.needsUser && (!card.options.isEmpty || card.kind == .page || card.isWaiting)
    }

    /// Screen geometry, set by the panel controller.
    var notchWidth: CGFloat = 190
    var notchHeight: CGFloat = 38
    var isNotchedDisplay: Bool = false
    var openedWidth: CGFloat = 540

    /// SwiftUI-measured height of the opened surface (for hit testing).
    var measuredOpenedHeight: CGFloat = 0
    /// Measured title, warning, composer, spacing, and panel padding.
    var measuredTimelineChromeHeight: CGFloat = 0 {
        didSet { updateOpenedHeightLimit() }
    }
    /// The screen's usable height, set by the panel controller.
    var visibleScreenHeight: CGFloat = 0 {
        didSet { updateOpenedHeightLimit() }
    }
    /// Last measured natural height of the opened list area — persisted
    /// across open cycles so reopening renders at the right size immediately
    /// instead of resizing mid-animation when the measurement lands.
    var cachedListHeight: CGFloat = 0

    /// Maximum measured surface height for the current screen.
    var maxOpenedContentHeight: CGFloat = IslandModel.minimumOpenedContentHeight {
        didSet {
            if oldValue != maxOpenedContentHeight { onMaximumOpenedHeightChanged?() }
        }
    }
    static let minimumOpenedContentHeight: CGFloat = 520
    static let minimumTimelineHeight: CGFloat = 380

    /// One-shot scroll request consumed by the opened timeline view.
    private(set) var timelineScrollRequest = 0
    private(set) var timelineScrollTarget: String?
    private(set) var timelineHighlightCardID: String?

    /// Resize the fixed panel when measured chrome means the timeline needs
    /// more room than the screen-based cap provides.
    var onMaximumOpenedHeightChanged: (() -> Void)?

    static func openedContentHeight(forVisibleHeight visibleHeight: CGFloat,
                                    chromeHeight: CGFloat = 0) -> CGFloat {
        max(minimumOpenedContentHeight, visibleHeight * 0.6,
            chromeHeight + minimumTimelineHeight)
    }

    private func updateOpenedHeightLimit() {
        let next = Self.openedContentHeight(forVisibleHeight: visibleScreenHeight,
                                            chromeHeight: measuredTimelineChromeHeight)
        if maxOpenedContentHeight != next { maxOpenedContentHeight = next }
    }

    // Wired by MainWindowController.
    var onNavigate: ((_ worktreePath: String, _ paneIndex: Int?) -> Void)?
    var onOptionTapped: ((_ card: Card, _ optionText: String) -> Void)?
    /// Jump to the pane that raised a card without resolving it.
    var onRevealCardSource: ((_ card: Card) -> Void)?
    /// Cards the user waved away with the island's ×. They leave the island
    /// only: the core still holds them, so the terminal's inline buttons,
    /// seahelm-web and Telegram keep offering them. In memory, per run.
    private(set) var hiddenCardIDs: Set<String> = []
    /// Bridge command submit (same handler as the First Mate composer).
    var onSubmitCommand: ((String) -> Void)?
    /// `/ @ #` autocomplete source — same provider as the cockpit composer.
    var commandMenuProvider: ((Character, String) -> [(name: String, desc: String)])?
    /// One-shot: when set, the opened surface prefills the command field with
    /// this text, focuses it, then clears the flag.
    var pendingCommandPrefill: String?
    /// One-shot: focus the command field without changing its text (Cmd+P).
    var pendingCommandFocus: Bool = false

    private var popRevertWork: DispatchWorkItem?
    private var usageRotationTimer: Timer?

    var isOpened: Bool { state == .opened }

    deinit {
        usageRotationTimer?.invalidate()
    }

    /// Open the one timeline. User opens start unfiltered at the bottom; an
    /// event open can name the card that caused it.
    func open(reason: IslandOpenReason, targetCardID: String? = nil) {
        popRevertWork?.cancel()
        popRevertWork = nil
        openReason = reason
        isFilteringTimeline = false
        timelineHighlightCardID = reason == .event ? targetCardID : nil
        requestTimelineScroll(toCardID: reason == .event ? targetCardID : nil)
        // A page card that pops the island opens on its page.
        if reason == .event, let id = targetCardID, orders.contains(where: { $0.id == id && $0.kind == .page }) {
            openPageCardID = id
        }
        state = .opened
    }

    /// Show a page card in place of the timeline. It holds the island open
    /// as a click would: a page is filled in, not glanced at.
    func openPage(_ card: Card) {
        guard card.kind == .page else { return }
        openPageCardID = card.id
        if isOpened { openReason = .click }
    }

    /// Back to the timeline.
    func closePage() {
        openPageCardID = nil
    }

    /// The user is at work in the page: keep the island open past the
    /// pointer leaving it.
    func engagePage() {
        if isOpened, openPageCardID != nil { openReason = .click }
    }

    /// Esc first clears the filter; the next press closes the island.
    func escape() -> Bool {
        guard isOpened else { return false }
        if openPageCardID != nil {
            closePage()
        } else if isFilteringTimeline {
            isFilteringTimeline = false
        } else {
            close()
        }
        return true
    }

    func close() {
        popRevertWork?.cancel()
        popRevertWork = nil
        isFilteringTimeline = false
        openReason = nil
        // The web view goes with the surface; the next open starts on the
        // timeline, where the card's row offers its page again.
        openPageCardID = nil
        state = .closed
    }

    func toggleTimelineFilter() {
        guard pendingCardCount > 0 || isFilteringTimeline else { return }
        isFilteringTimeline.toggle()
    }

    /// Called after a send succeeds. The composer stays in place and the
    /// newest timeline content becomes visible.
    func didSendMessage() {
        isFilteringTimeline = false
        requestTimelineScroll(toCardID: nil)
    }

    func requestTimelineScroll(toCardID cardID: String?) {
        timelineScrollTarget = cardID.map { "card:\($0)" }
        timelineScrollRequest += 1
    }

    /// New timeline rows follow only when the user was already at the bottom.
    /// Content refreshes that merely update existing rows never move the view.
    func timelineDidRefresh(previousScrollIDs: Set<String>, currentScrollIDs: Set<String>, isAtBottom: Bool) {
        guard isAtBottom, !currentScrollIDs.subtracting(previousScrollIDs).isEmpty else { return }
        requestTimelineScroll(toCardID: nil)
    }

    /// The arrival highlight belongs to one scroll request only.
    func consumeTimelineHighlightCardID() -> String? {
        defer { timelineHighlightCardID = nil }
        return timelineHighlightCardID
    }

    /// ⌘J focuses the composer on an already-open island and brings the newest
    /// conversation into view. It does not close the surface.
    func focusFirstMateComposer() {
        guard isOpened else { return }
        isFilteringTimeline = false
        pendingCommandFocus = true
        requestTimelineScroll(toCardID: nil)
    }

    func answerCard(_ card: Card, optionText: String) {
        onOptionTapped?(card, optionText)
    }

    /// The island's ×: out of the island, not out of the core.
    func dismissCard(_ card: Card) {
        hiddenCardIDs.insert(card.id)
        orders = Self.shown(orders, hiding: hiddenCardIDs)
    }

    /// The live cards the island shows: all but the ones it hid. Hidden ids
    /// whose card is gone from the core are forgotten.
    func showCards(_ cards: [Card]) {
        let live = Set(cards.map(\.id))
        if !hiddenCardIDs.isSubset(of: live) { hiddenCardIDs.formIntersection(live) }
        let next = Self.shown(cards, hiding: hiddenCardIDs)
        if orders != next { orders = next }
    }

    static func shown(_ cards: [Card], hiding hidden: Set<String>) -> [Card] {
        hidden.isEmpty ? cards : cards.filter { !hidden.contains($0.id) }
    }

    func turnOnFirstMate() {
        onTurnOnFirstMate?()
    }

    func stopFirstMate() {
        onInterruptFirstMate?()
        focusFirstMateComposer()
    }

    /// Card content is a navigation target; its answer controls remain owned
    /// by the live CardDeck card. First Mate cards stay in the island and keep
    /// the current conversation position.
    func revealCard(_ card: Card) {
        if card.paneSessionKey == FirstMatePane.sessionName || card.isFirstMates {
            if !isOpened {
                open(reason: .click)
            }
            return
        }
        onRevealCardSource?(card)
        close()
    }

    /// Brief scale "pop" of the closed pill to draw attention to a new event.
    func pop() {
        guard state == .closed || state == .popping else { return }
        state = .popping
        popRevertWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.state == .popping else { return }
            self.state = .closed
        }
        popRevertWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.popDuration, execute: work)
    }

    // MARK: - Usage readouts

    static let usageRotationInterval: TimeInterval = 6
    /// Width one rotated window ("✦ 5h 11% 4h1m") needs in the pill's wing.
    static let pillUsageWidth: CGFloat = 118

    /// One rotated frame of the closed pill: a single window plus its
    /// provider's icon.
    struct PillUsageFrame: Equatable {
        let logoName: String
        let segment: UsageReadoutSegment
    }

    /// Every known window, flattened across providers — Claude 5h, Claude 7d,
    /// Codex 5h — so the pill rotates one window at a time instead of trying
    /// to fit a whole provider into a wing.
    /// Windows with no reading ("--") are skipped while any window has one,
    /// so the pill does not spend a turn in three on a blank.
    var pillFrames: [PillUsageFrame] {
        let all = usageReadouts.flatMap { readout in
            readout.segments.map { PillUsageFrame(logoName: readout.logoName, segment: $0) }
        }
        let known = all.filter { $0.segment.severity != .unknown }
        return known.isEmpty ? all : known
    }

    /// The window currently on show. Pending orders own the left wing, so
    /// usage steps aside while one is waiting.
    var pillUsage: PillUsageFrame? {
        guard orders.isEmpty else { return nil }
        let frames = pillFrames
        guard !frames.isEmpty else { return nil }
        return frames[min(pillUsageIndex, frames.count - 1)]
    }

    func setUsageReadouts(_ readouts: [UsageReadout]) {
        guard readouts != usageReadouts else { return }
        usageReadouts = readouts
        if pillUsageIndex >= pillFrames.count { pillUsageIndex = 0 }
        updateUsageRotation()
    }

    private func updateUsageRotation() {
        usageRotationTimer?.invalidate()
        usageRotationTimer = nil
        guard pillFrames.count > 1 else { return }
        let timer = Timer(timeInterval: Self.usageRotationInterval, repeats: true) { [weak self] _ in
            guard let self else { return }
            let count = self.pillFrames.count
            guard count > 0 else { return }
            self.pillUsageIndex = (self.pillUsageIndex + 1) % count
        }
        // .common so the rotation keeps ticking while a menu or drag has the
        // main run loop in tracking mode.
        RunLoop.main.add(timer, forMode: .common)
        usageRotationTimer = timer
    }

    /// Extra width each wing takes on while a usage window is showing. Applied
    /// to both wings so the centre spacer stays locked to the hardware notch.
    var wingUsageWidth: CGFloat { pillUsage == nil ? 0 : Self.pillUsageWidth }

    /// Width of the closed pill. On a notched display it is locked to the
    /// physical notch plus symmetric wings so it merges with the hardware
    /// notch; on external displays it is a fixed simulated-notch width.
    var closedWidth: CGFloat {
        let popBonus: CGFloat = state == .popping ? 18 : 0
        let base = isNotchedDisplay ? notchWidth + 88 : min(360, notchWidth + 170)
        return base + wingUsageWidth * 2 + popBonus
    }

    /// Sessions needing attention first, then the rest — pill tile order.
    var tileRows: [IslandAgentRow] {
        rows.sorted { statusRank($0.status) > statusRank($1.status) }
    }

    /// Opened list: group by repo, attention-first within each group.
    /// Projects themselves sort by their hottest status so a flaming seahelm
    /// group floats above a quiet saas-mono block.
    var projectGroups: [IslandProjectGroup] {
        Self.groupedByProject(rows)
    }

    static func groupedByProject(_ rows: [IslandAgentRow]) -> [IslandProjectGroup] {
        var order: [String] = []
        var buckets: [String: [IslandAgentRow]] = [:]
        for row in rows {
            if buckets[row.project] == nil {
                order.append(row.project)
                buckets[row.project] = []
            }
            buckets[row.project, default: []].append(row)
        }
        let groups = order.map { project -> IslandProjectGroup in
            let sorted = (buckets[project] ?? []).sorted {
                if statusRank($0.status) != statusRank($1.status) {
                    return statusRank($0.status) > statusRank($1.status)
                }
                return ($0.branch, $0.id) < ($1.branch, $1.id)
            }
            return IslandProjectGroup(id: project, project: project, rows: sorted)
        }
        return groups.sorted {
            let lhs = $0.rows.map { statusRank($0.status) }.max() ?? 0
            let rhs = $1.rows.map { statusRank($0.status) }.max() ?? 0
            if lhs != rhs { return lhs > rhs }
            return $0.project < $1.project
        }
    }

    static func statusRank(_ s: AgentStatus) -> Int {
        switch s {
        case .error: return 5
        case .waiting: return 4
        case .running: return 3
        case .idle: return 2
        case .exited: return 1
        case .unknown: return 0
        }
    }

    private func statusRank(_ s: AgentStatus) -> Int { Self.statusRank(s) }
}
