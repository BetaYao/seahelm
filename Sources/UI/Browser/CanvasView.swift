import AppKit
import WebKit

/// An `.excalidraw` file as the Browser shows it: Excalidraw (clients/canvas,
/// bundled in Contents/Resources/canvas) in a `WKWebView`, editing the file
/// itself. The page holds no state of its own: this view reads the file, hands
/// the text in, and writes back each change the page posts (debounced there),
/// so the drawing is the file — in git, and readable and writable by agents.
/// A change made to the file by anyone else (an agent writing it) is picked
/// up within a second and shown.
///
/// The page loads from the app's own `seahelm-canvas://` scheme, on a
/// non-persistent data store, and can navigate nowhere: a link on an element
/// goes to the system.
final class CanvasView: NSView, WKNavigationDelegate, WKUIDelegate {

    /// Every canvas built and not yet freed, so quitting can write out what
    /// each has not posted yet.
    private static let live = NSHashTable<CanvasView>.weakObjects()

    let file: CanvasFile
    let webView: WKWebView
    private var pageReady = false
    private var poll: Timer?
    private var themeObserver: NSObjectProtocol?

    init(path: String) {
        file = CanvasFile(path: path)
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(CanvasSchemeHandler(), forURLScheme: CanvasSchemeHandler.scheme)
        let proxy = CanvasMessageProxy()
        config.userContentController.add(proxy, name: "seahelmCanvas")
        webView = WKWebView(frame: .zero, configuration: config)
        super.init(frame: .zero)
        proxy.target = self
        Self.live.add(self)
        setAccessibilityIdentifier("browser.canvas")

        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.translatesAutoresizingMaskIntoConstraints = false
        webView.setAccessibilityIdentifier("browser.canvas.page")
        // No white flash before Excalidraw paints its own background.
        webView.setValue(false, forKey: "drawsBackground")
        addSubview(webView)
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: topAnchor),
            webView.leadingAnchor.constraint(equalTo: leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: trailingAnchor),
            webView.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        webView.load(URLRequest(url: CanvasSchemeHandler.indexURL))

        themeObserver = NotificationCenter.default.addObserver(
            forName: .ghosttyColorSchemeDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            self?.call("seahelmCanvas.setTheme(theme)", ["theme": Self.theme])
        }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    deinit {
        poll?.invalidate()
        themeObserver.map(NotificationCenter.default.removeObserver)
    }

    func focus() {
        window?.makeFirstResponder(webView)
    }

    /// Write out an edit the page has not posted yet (it waits 300 ms for the
    /// user to stop). The view stays alive until the page has answered, so a
    /// tab closed right after a stroke keeps the stroke.
    func flush(then done: (() -> Void)? = nil) {
        guard pageReady else { done?(); return }
        webView.evaluateJavaScript("seahelmCanvas.flush()") { [self] result, _ in
            if let json = result as? String {
                file.save(json, then: done)
            } else {
                done?()
            }
        }
    }

    /// Whether any canvas is built, so quitting has something to wait for.
    static var anyLive: Bool { live.count > 0 }

    /// Write out every canvas's unposted edit, then `done` on the main
    /// thread: once all are on disk, or after `timeout` (a page that never
    /// answers does not hold up quitting).
    static func flushAll(timeout: TimeInterval = 1.5, then done: @escaping () -> Void) {
        let views = live.allObjects
        var finished = false
        let finish = {
            guard !finished else { return }
            finished = true
            done()
        }
        let group = DispatchGroup()
        for view in views {
            group.enter()
            view.flush { group.leave() }
        }
        group.notify(queue: .main, execute: finish)
        DispatchQueue.main.asyncAfter(deadline: .now() + timeout, execute: finish)
    }

    // MARK: Page messages

    fileprivate func receive(_ body: Any) {
        guard let message = body as? [String: Any], let type = message["type"] as? String else { return }
        switch type {
        case "ready":
            pageReady = true
            loadFile(initial: true)
            startPolling()
        case "change":
            if let json = message["json"] as? String { file.save(json) }
        case "openLink":
            if let text = message["url"] as? String, let url = CanvasView.externalURL(text) {
                NSWorkspace.shared.open(url)
            }
        case "error":
            NSLog("Canvas \(file.path): \(message["message"] ?? "")")
        default:
            break
        }
    }

    private func loadFile(initial: Bool) {
        let file = self.file
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let text = file.load()
            DispatchQueue.main.async {
                guard let self else { return }
                if initial {
                    self.call("seahelmCanvas.load(text, options)",
                              ["text": text, "options": ["theme": Self.theme, "langCode": Self.langCode]])
                } else {
                    self.call("seahelmCanvas.load(text)", ["text": text])
                }
            }
        }
    }

    /// Once a second while on screen: an outside write to the file is shown.
    private func startPolling() {
        poll?.invalidate()
        poll = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            guard let self, self.window != nil, !self.isHiddenOrHasHiddenAncestor else { return }
            if self.file.changedOnDisk() { self.loadFile(initial: false) }
        }
    }

    private func call(_ body: String, _ arguments: [String: Any]) {
        guard pageReady else { return }
        webView.callAsyncJavaScript(body, arguments: arguments, in: nil, in: .page) { result in
            if case .failure(let error) = result { NSLog("Canvas call failed: \(error)") }
        }
    }

    // MARK: Navigation

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        if action.request.url?.scheme == CanvasSchemeHandler.scheme {
            decisionHandler(.allow)
            return
        }
        if action.navigationType == .linkActivated, let url = action.request.url.flatMap({ Self.externalURL($0.absoluteString) }) {
            NSWorkspace.shared.open(url)
        }
        decisionHandler(.cancel)
    }

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = action.request.url.flatMap({ Self.externalURL($0.absoluteString) }) {
            NSWorkspace.shared.open(url)
        }
        return nil
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        pageReady = false
        webView.load(URLRequest(url: CanvasSchemeHandler.indexURL))
    }

    // MARK: Facts

    static var theme: String { GhosttyBridge.terminalIsDark ? "dark" : "light" }

    /// Excalidraw's language for the user's first preferred one; English
    /// for any it has no `langCode` table entry here.
    static var langCode: String { langCode(for: Locale.preferredLanguages.first ?? "en") }

    static func langCode(for preferred: String) -> String {
        let id = preferred.lowercased()
        if id.hasPrefix("zh") {
            return id.contains("hant") || id.hasSuffix("-tw") || id.hasSuffix("-hk") ? "zh-TW" : "zh-CN"
        }
        let table = ["ja": "ja-JP", "ko": "ko-KR", "de": "de-DE", "fr": "fr-FR", "es": "es-ES",
                     "it": "it-IT", "pt": "pt-BR", "ru": "ru-RU"]
        let base = String(id.prefix(while: { $0 != "-" && $0 != "_" }))
        return table[base] ?? "en"
    }

    /// A link the system may open: web and mail addresses only, never a
    /// file or an app's own scheme written into a drawing.
    static func externalURL(_ text: String) -> URL? {
        guard let url = URL(string: text.trimmingCharacters(in: .whitespaces)),
              let scheme = url.scheme?.lowercased(),
              ["http", "https", "mailto"].contains(scheme) else { return nil }
        return url
    }
}

/// The script handler, apart from the view: `WKUserContentController`
/// holds its handlers strongly, which would keep the view alive for good.
private final class CanvasMessageProxy: NSObject, WKScriptMessageHandler {
    weak var target: CanvasView?

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.receive(message.body)
    }
}

/// The file a canvas edits. Writes are atomic and remembered, so the poll
/// tells an outside write from the page's own. Thread-safe: reads and
/// writes run off the main thread.
final class CanvasFile {
    let path: String
    private let lock = NSLock()
    /// The text last read from or written to the file, and its date then.
    private var known: String?
    private var knownDate: Date?
    private let queue = DispatchQueue(label: "seahelm.canvas.file")

    init(path: String) { self.path = path }

    /// What a new canvas file starts as.
    static let emptyScene = """
    {
      "type": "excalidraw",
      "version": 2,
      "source": "seahelm",
      "elements": [],
      "appState": {},
      "files": {}
    }

    """

    static func isCanvas(_ path: String) -> Bool {
        path.lowercased().hasSuffix(".excalidraw")
    }

    /// The file's text; empty when it does not exist yet (a new canvas is
    /// written on its first edit).
    func load() -> String {
        let text = (try? String(contentsOfFile: path, encoding: .utf8)) ?? ""
        lock.lock()
        known = text
        knownDate = modificationDate()
        lock.unlock()
        return text
    }

    /// Write `text`, unless it is what the file already says. In order, off
    /// the caller's thread.
    func save(_ text: String, then done: (() -> Void)? = nil) {
        queue.async { [self] in
            defer { if let done { DispatchQueue.main.async(execute: done) } }
            // Known before it lands, so a poll in between reads the new
            // text as this side's own.
            lock.lock()
            let same = known == text
            known = text
            lock.unlock()
            guard !same else { return }
            do {
                try FileManager.default.createDirectory(
                    atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
                try text.write(toFile: path, atomically: true, encoding: .utf8)
                lock.lock()
                knownDate = modificationDate()
                lock.unlock()
            } catch {
                NSLog("Canvas save failed for \(path): \(error)")
            }
        }
    }

    /// Someone else wrote the file since this side last read or wrote it.
    func changedOnDisk() -> Bool {
        let date = modificationDate()
        lock.lock()
        defer { lock.unlock() }
        guard let date, date != knownDate else { return false }
        // A touch that left the text alone is no change.
        if let text = try? String(contentsOfFile: path, encoding: .utf8), text == known {
            knownDate = date
            return false
        }
        return true
    }

    private func modificationDate() -> Date? {
        (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date
    }
}

/// Serves the bundled canvas page (Contents/Resources/canvas) at
/// `seahelm-canvas://app/…`. Nothing outside that directory is reachable.
final class CanvasSchemeHandler: NSObject, WKURLSchemeHandler {
    static let scheme = "seahelm-canvas"
    static let indexURL = URL(string: "\(scheme)://app/index.html")!

    private let root: URL?
    private var stopped = Set<ObjectIdentifier>()

    init(root: URL? = Bundle.main.resourceURL?.appendingPathComponent("canvas", isDirectory: true)) {
        self.root = root
    }

    /// The file `url` names under `root`, nil for anything that would leave it.
    static func file(for url: URL, root: URL) -> URL? {
        var relative = url.path
        while relative.hasPrefix("/") { relative.removeFirst() }
        if relative.isEmpty { relative = "index.html" }
        let base = root.standardizedFileURL.resolvingSymlinksInPath()
        let candidate = base.appendingPathComponent(relative).standardizedFileURL.resolvingSymlinksInPath()
        guard candidate.path.hasPrefix(base.path + "/") else { return nil }
        return candidate
    }

    static func mimeType(for file: URL) -> String {
        switch file.pathExtension.lowercased() {
        case "html": return "text/html"
        case "js", "mjs": return "text/javascript"
        case "css": return "text/css"
        case "json": return "application/json"
        case "svg": return "image/svg+xml"
        case "png": return "image/png"
        case "woff2": return "font/woff2"
        case "woff": return "font/woff"
        case "ttf": return "font/ttf"
        case "wasm": return "application/wasm"
        default: return "application/octet-stream"
        }
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        let id = ObjectIdentifier(task)
        stopped.remove(id)
        guard let url = task.request.url, let root,
              let file = Self.file(for: url, root: root),
              let data = try? Data(contentsOf: file) else {
            let url = task.request.url ?? Self.indexURL
            task.didReceive(HTTPURLResponse(url: url, statusCode: 404, httpVersion: "HTTP/1.1", headerFields: nil)!)
            task.didFinish()
            return
        }
        let headers = ["Content-Type": Self.mimeType(for: file), "Content-Length": String(data.count)]
        task.didReceive(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!)
        guard !stopped.contains(id) else { return }
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {
        stopped.insert(ObjectIdentifier(task))
    }
}
