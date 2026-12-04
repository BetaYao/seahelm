import AppKit

/// A worktree's Browser: the files and changes opened from the side panel's
/// Files / Changes tabs or a terminal's Preview, and web pages (a terminal's
/// local links, "+", the address field), one tab each, shown in the
/// window's Browser column. One per worktree; the dashboard swaps the selected
/// worktree's into the column. The tab strip is the Browser header's — this
/// view publishes its tabs (`stripItems`, `activeKey`) and the dashboard
/// draws them there.
///
/// Each tab's content keeps the overlay's toolbar (Close / Save / Preview) in
/// its embedded form (`CenterOverlayView(embedded:)`): no Esc, and ⌘S only
/// while the keyboard is in this view, so neither is taken from a terminal.
final class BrowserPaneView: NSView {

    enum Item: Equatable {
        case file(path: String)
        case change(worktreePath: String, path: String)
        /// A web tab: its own id (it navigates, so its address is no name for
        /// it) and the page it shows, nil while blank.
        case web(id: String, url: URL?)
        /// A repository's open pull requests, and one of them.
        case pullRequests(owner: String, repo: String)
        case pullRequest(owner: String, repo: String, number: Int)
        /// A new tab: the start page, until something is picked on it, which
        /// then takes this tab's place. Never kept across launches.
        case start(id: String)

        /// A new web tab on `url`.
        static func web(_ url: URL?) -> Item { .web(id: UUID().uuidString, url: url) }
        static func start() -> Item { .start(id: UUID().uuidString) }

        var key: String {
            switch self {
            case .file(let path): return "file:\(path)"
            case .change(_, let path): return "change:\(path)"
            case .web(let id, _): return "web:\(id)"
            case .pullRequests(let owner, let repo): return "prs:\(owner)/\(repo)"
            case .pullRequest(let owner, let repo, let number): return "pr:\(owner)/\(repo)#\(number)"
            case .start(let id): return "start:\(id)"
            }
        }

        /// What makes two items the same thing to the recent list: a page by
        /// its address, whichever tab showed it.
        var recentKey: String? {
            switch self {
            case .web(_, let url): return url.map { "url:" + Item.pageKey($0) }
            case .start: return nil
            default: return key
            }
        }

        var title: String {
            switch self {
            case .file(let path):
                return URL(fileURLWithPath: path).lastPathComponent
            case .change(_, let path):
                let name = URL(fileURLWithPath: path).lastPathComponent
                return name.isEmpty ? "Changes" : "Δ \(name)"
            case .web(_, let url):
                guard let url else { return "New Tab" }
                if let host = url.host {
                    return url.port.map { "\(host):\($0)" } ?? host
                }
                return url.absoluteString
            case .pullRequests:
                return "Pull Requests"
            case .pullRequest(_, _, let number):
                return "PR #\(number)"
            case .start:
                return "New Tab"
            }
        }

        /// What the start page's recent list marks the item with.
        var symbol: String {
            switch self {
            case .file(let path): return CanvasFile.isCanvas(path) ? "scribble.variable" : "doc.text"
            case .change: return "plusminus"
            case .web: return "globe"
            case .pullRequests: return "list.bullet"
            case .pullRequest: return "arrow.triangle.pull"
            case .start: return "plus"
            }
        }

        /// An address, give or take a trailing slash (and `0.0.0.0`, which
        /// loads as 127.0.0.1).
        static func pageKey(_ url: URL) -> String {
            var s = TerminalLinkRoute.loadable(url).absoluteString
            while s.hasSuffix("/") { s.removeLast() }
            return s
        }

        var webURL: URL? {
            if case .web(_, let url) = self { return url }
            return nil
        }
    }

    private struct Tab {
        var item: Item
        /// Built the first time the tab is shown: a restored Browser opens
        /// no editor, diff or page until it is looked at.
        var content: NSView?
        /// A web page's own title, once it has one.
        var pageTitle: String?

        var title: String { pageTitle ?? item.title }
    }

    /// The GitHub client for a repository's PR tabs, nil without a token.
    /// Set by the dashboard.
    var prService: ((_ owner: String, _ repo: String) -> GitHubPRService?)?

    /// Tabs opened, closed or switched: the header's strip redraws.
    var onTabsChange: (() -> Void)?

    /// The user closed the last tab: the dashboard hides the Browser.
    var onLastTabClosed: (() -> Void)?

    /// The worktree this Browser belongs to: where "New Canvas" puts its file.
    /// Set by the dashboard.
    var worktreePath: String?

    static let recentLimit = 10

    private let host = NSView()
    private let emptyView = BrowserEmptyView()
    private var tabs: [Tab] = []
    private(set) var activeKey: String?
    /// Most recent first, what the empty page offers to open again.
    private(set) var recent: [Item] = []

    var isEmpty: Bool { tabs.isEmpty }

    /// The tab on screen's title.
    var title: String {
        tabs.first(where: { $0.item.key == activeKey })?.title ?? "Browser"
    }

    /// The tabs as the header's strip draws them.
    var stripItems: [EditTabStripView.Item] {
        tabs.map { EditTabStripView.Item(id: $0.item.key, title: $0.title, closable: true) }
    }

    var itemsForTesting: [Item] { tabs.map(\.item) }
    func contentForTesting(_ key: String) -> NSView? { tabs.first(where: { $0.item.key == key })?.content }
    var builtTabCountForTesting: Int { tabs.filter { $0.content != nil }.count }
    func pickRecentForTesting(_ key: String) { emptyView.onPick?(key) }
    func submitAddressForTesting(_ text: String) { emptyView.onSubmitAddress?(text) }
    var activeItemForTesting: Item? { tabs.first(where: { $0.item.key == activeKey })?.item }
    var showsEmptyPageForTesting: Bool { !emptyView.isHidden }

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Browser")
        setAccessibilityIdentifier("browser.pane")

        host.translatesAutoresizingMaskIntoConstraints = false
        emptyView.translatesAutoresizingMaskIntoConstraints = false
        addSubview(host)
        addSubview(emptyView)
        NSLayoutConstraint.activate([
            host.topAnchor.constraint(equalTo: topAnchor),
            host.leadingAnchor.constraint(equalTo: leadingAnchor),
            host.trailingAnchor.constraint(equalTo: trailingAnchor),
            host.bottomAnchor.constraint(equalTo: bottomAnchor),
            emptyView.topAnchor.constraint(equalTo: topAnchor),
            emptyView.leadingAnchor.constraint(equalTo: leadingAnchor),
            emptyView.trailingAnchor.constraint(equalTo: trailingAnchor),
            emptyView.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        wireStartPage(emptyView, replacing: nil)
        refreshEmptyPage()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    // MARK: Tabs

    /// Show `item`, opening a tab for it unless it has one — right of the tab
    /// on screen. A change, a PR or a PR list is read again when reopened
    /// (they move on, and a token may have turned up since); a file keeps its editor, and with it unsaved edits; a page already on
    /// show in a tab is that tab.
    func open(_ item: Item) {
        let key: String
        if let i = existingIndex(for: item) {
            key = tabs[i].item.key
            switch item {
            case .change, .pullRequest, .pullRequests:
                let old = tabs[i].content
                tabs[i].content = makeContent(item)
                tabs[i].pageTitle = nil
                old.map(retire)
            default:
                break
            }
        } else {
            key = item.key
            let at = tabs.firstIndex(where: { $0.item.key == activeKey }).map { $0 + 1 } ?? tabs.count
            tabs.insert(Tab(item: item, content: makeContent(item)), at: at)
        }
        remember(item)
        select(key)
    }

    /// A new tab on the start page, its address field taking the keyboard.
    func openNewTab() {
        open(.start())
        focusContent()
    }

    /// Put `item` where the tab `key` is (a start page, once something is
    /// picked on it). An item open already is selected instead, and the
    /// start page goes.
    func replace(_ key: String, with item: Item) {
        guard let i = tabs.firstIndex(where: { $0.item.key == key }) else {
            open(item)
            return
        }
        if existingIndex(for: item) != nil {
            close(key)
            open(item)
            return
        }
        let old = tabs[i].content
        tabs[i] = Tab(item: item, content: makeContent(item))
        old.map(retire)
        remember(item)
        select(item.key)
    }

    /// An empty canvas file at the top of the worktree, `untitled.excalidraw`
    /// or the first `untitled-N.excalidraw` that is free, opened in place of
    /// the tab `key` (or in a tab of its own). Nil when there is no worktree
    /// or the file cannot be written.
    @discardableResult
    func newCanvas(replacing key: String?) -> String? {
        guard let worktreePath else { return nil }
        let path = Self.freeCanvasPath(in: worktreePath)
        do {
            try CanvasFile.emptyScene.write(toFile: path, atomically: true, encoding: .utf8)
        } catch {
            NSLog("New canvas failed at \(path): \(error)")
            NSSound.beep()
            return nil
        }
        if let key { replace(key, with: .file(path: path)) } else { open(.file(path: path)) }
        return path
    }

    static func freeCanvasPath(in dir: String,
                               exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> String {
        let base = (dir as NSString).appendingPathComponent("untitled")
        var path = base + ".excalidraw"
        var n = 2
        while exists(path) {
            path = "\(base)-\(n).excalidraw"
            n += 1
        }
        return path
    }

    /// The start page acts on the tab it is in (`key`), or on the Browser
    /// with no tab open (nil): what is picked takes the start tab's place.
    private func wireStartPage(_ page: BrowserEmptyView, replacing key: String?) {
        let show: (Item) -> Void = { [weak self] item in
            guard let self else { return }
            if let key { self.replace(key, with: item) } else { self.open(item) }
            self.focusContent()
        }
        page.onPick = { [weak self] picked in
            guard let self, let item = self.recentItem(picked) else { return }
            show(item)
        }
        page.onSubmitAddress = { typed in
            guard let url = BrowserAddress.url(from: typed) else { return }
            show(.web(url))
        }
        page.onNewCanvas = { [weak self] in
            guard let self, self.newCanvas(replacing: key) != nil else { return }
            self.focusContent()
        }
    }

    private func existingIndex(for item: Item) -> Int? {
        if let url = item.webURL {
            return tabs.firstIndex { Self.samePage($0.item.webURL, url) }
        }
        return tabs.firstIndex(where: { $0.item.key == item.key })
    }

    private static func samePage(_ a: URL?, _ b: URL) -> Bool {
        guard let a else { return false }
        return Item.pageKey(a) == Item.pageKey(b)
    }

    private func remember(_ item: Item) {
        guard let rk = item.recentKey else { return }
        recent.removeAll { $0.recentKey == rk }
        recent.insert(item, at: 0)
        if recent.count > Self.recentLimit { recent.removeLast(recent.count - Self.recentLimit) }
        refreshRecent()
    }

    /// A recent page opens in a tab of its own; anything else is itself.
    private func recentItem(_ key: String) -> Item? {
        guard let item = recent.first(where: { $0.recentKey == key }) else { return nil }
        if let url = item.webURL { return .web(url) }
        return item
    }

    func select(_ key: String) {
        guard tabs.contains(where: { $0.item.key == key }) else { return }
        activeKey = key
        showActive()
        onTabsChange?()
    }

    /// Close a tab. The one on screen stays on screen; closing it shows its
    /// left neighbour. Closing the last one hides the Browser (`onLastTabClosed`);
    /// shown again, it opens on the empty page.
    func close(_ key: String) {
        guard let i = tabs.firstIndex(where: { $0.item.key == key }) else { return }
        let closed = tabs.remove(at: i)
        closed.content.map(retire)
        if tabs.isEmpty {
            activeKey = nil
        } else if activeKey == key {
            activeKey = tabs[max(0, i - 1)].item.key
        }
        showActive()
        onTabsChange?()
        if tabs.isEmpty { onLastTabClosed?() }
    }

    func closeActive() {
        if let activeKey { close(activeKey) }
    }

    /// Hand the keyboard to the tab on screen: its text view when it has one.
    func focusContent() {
        guard let window else { return }
        guard let content = tabs.first(where: { $0.item.key == activeKey })?.content else {
            emptyView.focus()
            return
        }
        if let web = content as? BrowserWebView {
            web.focus()
            return
        }
        if let page = content as? BrowserEmptyView {
            page.focus()
            return
        }
        if let canvas = Self.find(CanvasView.self, in: content) {
            canvas.focus()
            return
        }
        if let editor = Self.find(CodeEditorView.self, in: content) {
            editor.focusText()
            return
        }
        let target = Self.firstTextView(in: content) ?? content
        if window.firstResponder !== target { window.makeFirstResponder(target) }
    }

    // MARK: Persistence

    /// What is kept across launches: every tab but blank ones, which of
    /// them is on show, and the recent list.
    var persistedState: BrowserTabsState {
        let kept = tabs.filter { !Self.isBlank($0.item) }
        return BrowserTabsState(
            tabs: kept.map { BrowserTabRecord($0.item) },
            active: kept.firstIndex(where: { $0.item.key == activeKey }),
            recent: recent.map(BrowserTabRecord.init)
        )
    }

    /// Put back what `persistedState` kept. Nothing is built here: each tab's
    /// content is made when it is first shown — only the active one, now.
    func restore(_ state: BrowserTabsState) {
        tabs.forEach { $0.content.map(retire) }
        tabs = state.tabs.compactMap(\.item).map { Tab(item: $0, content: nil) }
        recent = Array(state.recent.compactMap(\.item).prefix(Self.recentLimit))
        activeKey = state.active.flatMap { tabs.indices.contains($0) ? tabs[$0].item.key : nil }
            ?? tabs.last?.item.key
        showActive()
    }

    private static func isBlank(_ item: Item) -> Bool {
        switch item {
        case .start, .web(_, nil): return true
        default: return false
        }
    }

    // MARK: Private

    private func showActive() {
        refreshEmptyPage()
        guard let i = tabs.firstIndex(where: { $0.item.key == activeKey }) else {
            host.subviews.forEach { $0.isHidden = true }
            return
        }
        let content: NSView
        if let built = tabs[i].content {
            content = built
        } else {
            content = makeContent(tabs[i].item)
            tabs[i].content = content
        }
        for sub in host.subviews where sub !== content { sub.isHidden = true }
        if content.superview !== host {
            content.removeFromSuperview()
            content.translatesAutoresizingMaskIntoConstraints = false
            host.addSubview(content)
            NSLayoutConstraint.activate([
                content.topAnchor.constraint(equalTo: host.topAnchor),
                content.leadingAnchor.constraint(equalTo: host.leadingAnchor),
                content.trailingAnchor.constraint(equalTo: host.trailingAnchor),
                content.bottomAnchor.constraint(equalTo: host.bottomAnchor),
            ])
        }
        content.isHidden = false
    }

    private func refreshEmptyPage() {
        emptyView.isHidden = !tabs.isEmpty
        host.isHidden = tabs.isEmpty
        refreshRecent()
    }

    private var recentEntries: [BrowserEmptyView.Entry] {
        recent.compactMap { item in
            item.recentKey.map { BrowserEmptyView.Entry(key: $0, title: item.title, symbol: item.symbol) }
        }
    }

    /// The empty page and every start tab offer the same list.
    private func refreshRecent() {
        let entries = recentEntries
        emptyView.setRecent(entries)
        for tab in tabs { (tab.content as? BrowserEmptyView)?.setRecent(entries) }
    }

    /// Out of the hierarchy now; CodeEdit teardown on the next turn so a close
    /// is not held up by it.
    private func retire(_ view: NSView) {
        (view as? BrowserWebView)?.stop()
        Self.find(CanvasView.self, in: view)?.flush()
        view.removeFromSuperview()
        DispatchQueue.main.async { _ = view }
    }

    private func makeContent(_ item: Item) -> NSView {
        let key = item.key
        let onClose: () -> Void = { [weak self] in self?.close(key) }
        switch item {
        case .web(_, let url):
            let web = BrowserWebView(url: url)
            web.onChange = { [weak self, weak web] in
                guard let self, let web, let i = self.tabs.firstIndex(where: { $0.item.key == key }) else { return }
                self.tabs[i].pageTitle = web.pageTitle
                if case .web(let id, _) = self.tabs[i].item, let url = web.currentURL {
                    let moved = self.tabs[i].item.webURL.map(Item.pageKey) != Item.pageKey(url)
                    self.tabs[i].item = .web(id: id, url: url)
                    if moved { self.remember(self.tabs[i].item) }
                }
                self.onTabsChange?()
            }
            return web
        case .start:
            let page = BrowserEmptyView()
            page.setRecent(recentEntries)
            wireStartPage(page, replacing: key)
            return page
        case .pullRequests(let owner, let repo):
            guard let service = prService?(owner, repo) else { return Self.noToken(onClose: onClose) }
            let list = PRListView(service: service)
            list.onSelectPR = { [weak self] pr in
                self?.open(.pullRequest(owner: owner, repo: repo, number: pr.number))
                self?.focusContent()
            }
            return CenterOverlayView(content: list, embedded: true, onClose: onClose)
        case .pullRequest(let owner, let repo, let number):
            guard let service = prService?(owner, repo) else { return Self.noToken(onClose: onClose) }
            let diff = PRDiffView(service: service, number: number)
            diff.onTitle = { [weak self] title in
                guard let self, let i = self.tabs.firstIndex(where: { $0.item.key == key }) else { return }
                self.tabs[i].pageTitle = title
                self.onTabsChange?()
            }
            diff.onShowList = { [weak self] in
                self?.open(.pullRequests(owner: owner, repo: repo))
                self?.focusContent()
            }
            return CenterOverlayView(content: diff, embedded: true, onClose: onClose)
        case .change(let worktreePath, let path):
            return CenterOverlayView(content: DiffReviewView(worktreePath: worktreePath, selectedPath: path),
                                     embedded: true, onClose: onClose)
        case .file(let path):
            if CanvasFile.isCanvas(path) {
                return CenterOverlayView(content: CanvasView(path: path), embedded: true, onClose: onClose)
            }
            if let media = MediaPreviewView.make(path: path) {
                return CenterOverlayView(content: media, embedded: true, onClose: onClose)
            }
            // A spinner first; bytes are read off-main, then the editor takes its place.
            let loading = CenterOverlayView(content: EditorLoadingView(), embedded: true, onClose: onClose)
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let text = FileContentView.readContent(at: path)
                DispatchQueue.main.async {
                    guard let self,
                          let i = self.tabs.firstIndex(where: { $0.item.key == key }),
                          self.tabs[i].content === loading else { return }
                    // Asked before the spinner leaves: once out of the window it
                    // is no longer first responder, and the editor would never
                    // get the keyboard the spinner was holding for it.
                    let hadKeyboard = self.window?.firstResponder === loading
                    self.tabs[i].content = Self.fileView(path: path, text: text, onClose: onClose)
                    self.retire(loading)
                    if self.activeKey == key {
                        self.showActive()
                        if hadKeyboard { self.focusContent() }
                    }
                }
            }
            return loading
        }
    }

    private static func noToken(onClose: @escaping () -> Void) -> NSView {
        let label = NSTextField(wrappingLabelWithString:
            "No GitHub token: set GITHUB_TOKEN, `git config github.token`, or sign in with `gh auth login`.")
        label.textColor = Theme.textSecondary
        label.alignment = .center
        return CenterOverlayView(content: label, embedded: true, onClose: onClose)
    }

    /// The editor (with Save / Preview) for text, else a read-only fallback.
    private static func fileView(path: String, text: String?, onClose: @escaping () -> Void) -> NSView {
        guard let text else {
            let fallback = MediaPreviewView.fallback(path: path) ?? FileContentView(path: path)
            return CenterOverlayView(content: fallback, embedded: true, onClose: onClose)
        }
        let editor = CodeEditorView(fileURL: URL(fileURLWithPath: path), text: text)
        weak var overlayRef: CenterOverlayView?
        let overlay = CenterOverlayView(
            content: editor,
            onSave: { [weak editor] in _ = editor?.save() },
            onPreview: editor.isPreviewable ? { [weak editor] in
                guard let editor else { return }
                overlayRef?.setPreviewing(editor.togglePreview())
            } : nil,
            embedded: true,
            onClose: onClose
        )
        overlayRef = overlay
        editor.onDirtyChange = { [weak overlay] dirty in overlay?.setDirty(dirty) }
        return overlay
    }

    private static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let hit = view as? T { return hit }
        for sub in view.subviews {
            if let hit = find(type, in: sub) { return hit }
        }
        return nil
    }

    private static func firstTextView(in view: NSView) -> NSView? {
        if let text = view as? NSTextView, text.acceptsFirstResponder { return text }
        for sub in view.subviews where !sub.isHidden {
            if let found = firstTextView(in: sub) { return found }
        }
        return nil
    }
}
