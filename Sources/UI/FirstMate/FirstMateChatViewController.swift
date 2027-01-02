import AppKit
import SwiftUI

/// AppKit host for the full-window First Mate conversation page (`FirstMateChatView`).
/// Lives in the center column of `DashboardViewController` as a first-class mode
/// alongside the worktree terminal split container, sharing `IslandModel` with
/// the Dynamic Island so both surfaces stay in lockstep.
final class FirstMateChatViewController: NSViewController {
    let islandModel: IslandModel
    let chatModel = FirstMateChatModel()

    private var hostingView: NSHostingView<FirstMateChatView>?
    private var messageStreamToken: Int?

    var onOpenFile: ((String) -> Void)? {
        didSet { chatModel.onOpenFile = onOpenFile }
    }
    var onToggleDocs: (() -> Void)? {
        didSet { chatModel.onToggleDocs = onToggleDocs }
    }
    var onClose: (() -> Void)? {
        didSet { chatModel.onClose = onClose }
    }

    init(islandModel: IslandModel) {
        self.islandModel = islandModel
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    deinit {
        if let token = messageStreamToken {
            CoreMessages.shared.unsubscribe(token)
        }
    }

    override func loadView() {
        let root = NSView()
        root.wantsLayer = true
        root.setAccessibilityIdentifier("firstMate.chatHost")

        chatModel.onLoadEarlier = { [weak self] in self?.loadEarlierHistory() }

        let swiftUIView = FirstMateChatView(island: islandModel, chat: chatModel)
        let host = NSHostingView(rootView: swiftUIView)
        host.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(host)
        NSLayoutConstraint.activate([
            host.topAnchor.constraint(equalTo: root.topAnchor),
            host.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            host.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            host.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])
        hostingView = host
        view = root
    }

    func didShow() {
        startLiveStreamIfNeeded()
        refreshSnapshot()
        chatModel.requestFocusAndScroll()
    }

    func setDocsOpen(_ open: Bool) {
        if chatModel.isDocsOpen != open {
            chatModel.isDocsOpen = open
        }
    }

    func focusComposer() {
        chatModel.requestFocusAndScroll()
    }

    // MARK: - Message Stream & Pagination

    private func startLiveStreamIfNeeded() {
        guard messageStreamToken == nil else { return }
        messageStreamToken = CoreMessages.shared.subscribe { [weak self] event in
            guard event.ringKey == FirstMatePane.sessionName || event.paneId == FirstMatePane.sessionName else {
                return
            }
            DispatchQueue.main.async {
                guard let self else { return }
                let merged = FirstMateTimelineModel.mergeMessages(
                    existing: self.islandModel.mateMessages,
                    incoming: [event]
                )
                if self.islandModel.mateMessages != merged {
                    self.islandModel.mateMessages = merged
                }
            }
        }
    }

    private func refreshSnapshot() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let messages = FirstMateLink.timeline()
            DispatchQueue.main.async {
                guard let self else { return }
                if self.islandModel.mateMessages != messages {
                    self.islandModel.mateMessages = messages
                }
            }
        }
    }

    private func loadEarlierHistory() {
        guard !chatModel.isLoadingHistory, chatModel.hasMoreHistory else { return }
        let combined = FirstMateTimelineModel.mergeMessages(
            existing: chatModel.olderMessages,
            incoming: islandModel.mateMessages
        )
        guard let beforeSeq = FirstMateTimelineModel.oldestSeq(in: combined) else {
            chatModel.hasMoreHistory = false
            return
        }
        chatModel.isLoadingHistory = true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let page = CoreMessages.shared.history(
                paneId: FirstMatePane.sessionName,
                beforeSeq: beforeSeq,
                limit: 60
            )
            DispatchQueue.main.async {
                guard let self else { return }
                self.chatModel.isLoadingHistory = false
                if !page.events.isEmpty {
                    self.chatModel.olderMessages = FirstMateTimelineModel.mergeMessages(
                        existing: self.chatModel.olderMessages,
                        incoming: page.events
                    )
                }
                self.chatModel.hasMoreHistory = page.hasMore && !page.events.isEmpty
            }
        }
    }
}
