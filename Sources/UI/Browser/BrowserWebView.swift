import AppKit
import WebKit

/// A web tab of the Browser column: back, forward, reload and an address bar
/// over a `WKWebView`. Every tab of every worktree shares the default
/// persistent data store, so a sign-in on a dev server holds across tabs and
/// relaunches. A link in the page navigates this tab, `target=_blank` and
/// `window.open` included; a link to something that is not a web page
/// (mailto:, an app scheme) goes to the system.
///
/// Blank (no URL yet) it shows the worktree's recently opened items under the
/// address bar, which takes the keyboard.
final class BrowserWebView: NSView, WKNavigationDelegate, WKUIDelegate, NSTextFieldDelegate {

    /// The page's title or address changed: the tab redraws.
    var onChange: (() -> Void)?
    /// A recent item was picked on the blank page: its key.
    var onPickRecent: ((String) -> Void)?

    let webView: WKWebView
    let addressField = NSTextField()
    private let backButton = NSButton()
    private let forwardButton = NSButton()
    private let reloadButton = NSButton()
    private let blankView = BrowserEmptyView(title: nil, showsAddress: false)
    private var observations: [NSKeyValueObservation] = []
    /// On screen is our page saying `currentURL` failed to load, not the page.
    private var showingError = false

    /// What the tab shows (or is loading), nil while blank.
    private(set) var currentURL: URL?

    var pageTitle: String? {
        let title = webView.title?.trimmingCharacters(in: .whitespaces) ?? ""
        return title.isEmpty ? nil : title
    }

    init(url: URL?) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .default()
        webView = WKWebView(frame: .zero, configuration: config)
        super.init(frame: .zero)
        setAccessibilityIdentifier("browser.web")

        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsBackForwardNavigationGestures = true
        webView.translatesAutoresizingMaskIntoConstraints = false
        webView.setAccessibilityIdentifier("browser.web.page")

        configure(backButton, symbol: "chevron.left", tip: "Back", action: #selector(goBack))
        configure(forwardButton, symbol: "chevron.right", tip: "Forward", action: #selector(goForward))
        configure(reloadButton, symbol: "arrow.clockwise", tip: "Reload", action: #selector(reloadOrStop))

        addressField.placeholderString = "Address or search"
        addressField.font = NSFont.systemFont(ofSize: 12)
        addressField.bezelStyle = .roundedBezel
        addressField.lineBreakMode = .byTruncatingTail
        addressField.cell?.isScrollable = true
        addressField.delegate = self
        addressField.translatesAutoresizingMaskIntoConstraints = false
        addressField.setAccessibilityIdentifier("browser.address")

        let bar = NSStackView(views: [backButton, forwardButton, reloadButton, addressField])
        bar.orientation = .horizontal
        bar.spacing = 4
        bar.edgeInsets = NSEdgeInsets(top: 0, left: 8, bottom: 0, right: 8)
        bar.translatesAutoresizingMaskIntoConstraints = false

        let separator = NSBox()
        separator.boxType = .separator
        separator.translatesAutoresizingMaskIntoConstraints = false

        blankView.translatesAutoresizingMaskIntoConstraints = false
        blankView.onPick = { [weak self] key in self?.onPickRecent?(key) }

        addSubview(bar)
        addSubview(separator)
        addSubview(webView)
        addSubview(blankView)
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: topAnchor),
            bar.leadingAnchor.constraint(equalTo: leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: trailingAnchor),
            bar.heightAnchor.constraint(equalToConstant: 34),
            separator.topAnchor.constraint(equalTo: bar.bottomAnchor),
            separator.leadingAnchor.constraint(equalTo: leadingAnchor),
            separator.trailingAnchor.constraint(equalTo: trailingAnchor),
            webView.topAnchor.constraint(equalTo: separator.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: trailingAnchor),
            webView.bottomAnchor.constraint(equalTo: bottomAnchor),
            blankView.topAnchor.constraint(equalTo: separator.bottomAnchor),
            blankView.leadingAnchor.constraint(equalTo: leadingAnchor),
            blankView.trailingAnchor.constraint(equalTo: trailingAnchor),
            blankView.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])

        observations = [
            webView.observe(\.title) { [weak self] _, _ in self?.changed() },
            webView.observe(\.url) { [weak self] view, _ in
                guard let self else { return }
                if let url = view.url, !self.showingError { self.currentURL = url }
                self.changed()
            },
            webView.observe(\.canGoBack) { [weak self] _, _ in self?.refreshButtons() },
            webView.observe(\.canGoForward) { [weak self] _, _ in self?.refreshButtons() },
            webView.observe(\.isLoading) { [weak self] _, _ in self?.refreshButtons() },
        ]

        if let url { load(url) } else { refreshBlank() }
        refreshButtons()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    deinit {
        observations.forEach { $0.invalidate() }
    }

    // MARK: API

    func load(_ url: URL) {
        let url = TerminalLinkRoute.loadable(url)
        currentURL = url
        showingError = false
        if url.isFileURL {
            webView.loadFileURL(url, allowingReadAccessTo: url.deletingLastPathComponent())
        } else {
            webView.load(URLRequest(url: url))
        }
        changed()
    }

    func setRecent(_ items: [(key: String, title: String)]) {
        blankView.setRecent(items)
    }

    var isBlank: Bool { currentURL == nil }

    /// The page when one is loaded, else the address bar.
    func focus() {
        guard let window else { return }
        if isBlank {
            window.makeFirstResponder(addressField)
        } else if window.firstResponder !== webView {
            window.makeFirstResponder(webView)
        }
    }

    func focusAddress() {
        window?.makeFirstResponder(addressField)
        addressField.currentEditor()?.selectAll(nil)
    }

    func stop() {
        webView.stopLoading()
    }

    /// ⌘L and ⌘R while the keyboard is in this tab.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard let responder = window?.firstResponder as? NSView, responder.isDescendant(of: self),
              event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command else {
            return super.performKeyEquivalent(with: event)
        }
        switch event.charactersIgnoringModifiers {
        case "l": focusAddress(); return true
        case "r": reloadOrStop(); return true
        case "[": webView.goBack(); return true
        case "]": webView.goForward(); return true
        default: return super.performKeyEquivalent(with: event)
        }
    }

    var blankShownForTesting: Bool { !blankView.isHidden }
    func submitAddressForTesting(_ text: String) { submit(text) }

    // MARK: Address bar

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        switch selector {
        case #selector(NSResponder.insertNewline(_:)):
            submit(addressField.stringValue)
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            // Esc puts back what the page is.
            addressField.stringValue = currentURL?.absoluteString ?? ""
            if !isBlank { window?.makeFirstResponder(webView) }
            return true
        default:
            return false
        }
    }

    private func submit(_ typed: String) {
        guard let url = BrowserAddress.url(from: typed) else { return }
        load(url)
        window?.makeFirstResponder(webView)
    }

    // MARK: Navigation

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        // A link or back/forward from our error page is a real page again.
        if action.navigationType != .other { showingError = false }
        guard let url = action.request.url, let scheme = url.scheme?.lowercased() else {
            decisionHandler(.allow); return
        }
        if ["http", "https", "file", "about", "blob", "data"].contains(scheme) {
            if action.targetFrame == nil {
                // target=_blank: this tab, not a window nobody hosts.
                webView.load(action.request)
                decisionHandler(.cancel)
            } else {
                decisionHandler(.allow)
            }
            return
        }
        decisionHandler(.cancel)
        if action.navigationType == .linkActivated {
            TerminalLinkOpener.open(url)
        }
    }

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if action.request.url != nil { webView.load(action.request) }
        return nil
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        refreshButtons()
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        refreshButtons()
        let nsError = error as NSError
        guard nsError.code != NSURLErrorCancelled else { return }
        let message = nsError.localizedDescription
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "<", with: "&lt;")
        showingError = true
        let page = """
            <html><body style="font: 13px -apple-system; color: #888; display: flex; \
            align-items: center; justify-content: center; height: 90vh; margin: 0">\
            <p>\(message)</p></body></html>
            """
        webView.loadHTMLString(page, baseURL: nil)
    }

    // MARK: Private

    private func configure(_ button: NSButton, symbol: String, tip: String, action: Selector) {
        button.image = NSImage(systemSymbolName: symbol, accessibilityDescription: tip)
        button.imagePosition = .imageOnly
        button.isBordered = false
        button.bezelStyle = .regularSquare
        button.toolTip = tip
        button.target = self
        button.action = action
        button.widthAnchor.constraint(equalToConstant: 22).isActive = true
        button.heightAnchor.constraint(equalToConstant: 22).isActive = true
    }

    @objc private func goBack() { webView.goBack() }
    @objc private func goForward() { webView.goForward() }
    @objc private func reloadOrStop() {
        if webView.isLoading {
            webView.stopLoading()
        } else if showingError, let currentURL {
            load(currentURL)
        } else if !isBlank {
            webView.reload()
        }
    }

    private func refreshButtons() {
        backButton.isEnabled = webView.canGoBack
        forwardButton.isEnabled = webView.canGoForward
        reloadButton.isEnabled = !isBlank
        let symbol = webView.isLoading ? "xmark" : "arrow.clockwise"
        reloadButton.image = NSImage(systemSymbolName: symbol, accessibilityDescription: webView.isLoading ? "Stop" : "Reload")
    }

    private func changed() {
        // An error page is loaded as HTML with no URL; keep the address typed.
        if addressField.currentEditor() == nil {
            addressField.stringValue = currentURL?.absoluteString ?? ""
        }
        refreshBlank()
        refreshButtons()
        onChange?()
    }

    private func refreshBlank() {
        blankView.isHidden = !isBlank
        webView.isHidden = isBlank
    }
}
