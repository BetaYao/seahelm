import AppKit
import WebKit

/// The canvas page with nothing on screen (`?headless`), for what agents ask
/// of a canvas through `seahelm canvas`: adding Mermaid or element skeletons
/// to a file, and drawing a file as a PNG. Both need the page — Mermaid lays
/// a diagram out in a DOM, and Excalidraw draws its own exports.
///
/// One web view, made on first use and kept, in a window that is never
/// shown (layout needs one). Main thread only.
final class CanvasRenderer: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    static let shared = CanvasRenderer()

    enum Failure: Error, Equatable {
        case notACanvas
        case unreadable(String)
        case page(String)
        case unwritable(String)

        var message: String {
            switch self {
            case .notACanvas: return "not an .excalidraw file"
            case .unreadable(let why): return "cannot read the file: \(why)"
            case .page(let why): return why
            case .unwritable(let why): return "cannot write: \(why)"
            }
        }
    }

    enum Input {
        case mermaid(String)
        /// Excalidraw element skeletons, as JSON values.
        case elements([Any])
    }

    private var webView: WKWebView?
    private var window: NSWindow?
    private var ready = false
    private var waiting: [() -> Void] = []

    // MARK: API

    /// Add `input` to the canvas at `path` (made if missing), below what is
    /// there; the file is written. A tab showing the file picks the change up
    /// from disk. Answers how many elements were added.
    func add(_ input: Input, to path: String, completion: @escaping (Result<Int, Failure>) -> Void) {
        guard CanvasFile.isCanvas(path) else { return completion(.failure(.notACanvas)) }
        let text: String
        switch Self.read(path) {
        case .success(let t): text = t
        case .failure(let f): return completion(.failure(f))
        }
        let argument: [String: Any]
        switch input {
        case .mermaid(let source): argument = ["mermaid": source]
        case .elements(let elements): argument = ["elements": elements]
        }
        run("return await seahelmCanvasTools.compose(text, input)", ["text": text, "input": argument]) { result in
            switch result {
            case .failure(let f):
                completion(.failure(f))
            case .success(let value):
                guard let dict = value as? [String: Any], let json = dict["json"] as? String else {
                    return completion(.failure(.page("the page gave no scene")))
                }
                do {
                    try FileManager.default.createDirectory(
                        atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
                    try json.write(toFile: path, atomically: true, encoding: .utf8)
                } catch {
                    return completion(.failure(.unwritable(error.localizedDescription)))
                }
                completion(.success((dict["added"] as? NSNumber)?.intValue ?? 0))
            }
        }
    }

    /// The canvas at `path` drawn as PNG data.
    func png(of path: String, scale: Double, dark: Bool, completion: @escaping (Result<Data, Failure>) -> Void) {
        guard CanvasFile.isCanvas(path) else { return completion(.failure(.notACanvas)) }
        guard FileManager.default.fileExists(atPath: path) else {
            return completion(.failure(.unreadable("no such file")))
        }
        let text: String
        switch Self.read(path) {
        case .success(let t): text = t
        case .failure(let f): return completion(.failure(f))
        }
        run("return await seahelmCanvasTools.png(text, options)",
            ["text": text, "options": ["scale": scale, "dark": dark]]) { result in
            switch result {
            case .failure(let f):
                completion(.failure(f))
            case .success(let value):
                guard let url = value as? String, let data = Self.decodeDataURL(url) else {
                    return completion(.failure(.page("the page gave no image")))
                }
                completion(.success(data))
            }
        }
    }

    static func decodeDataURL(_ url: String) -> Data? {
        guard url.hasPrefix("data:"), let comma = url.firstIndex(of: ",") else { return nil }
        return Data(base64Encoded: String(url[url.index(after: comma)...]))
    }

    // MARK: Page

    private static func read(_ path: String) -> Result<String, Failure> {
        guard FileManager.default.fileExists(atPath: path) else { return .success("") }
        do {
            return .success(try String(contentsOfFile: path, encoding: .utf8))
        } catch {
            return .failure(.unreadable(error.localizedDescription))
        }
    }

    private func run(_ body: String, _ arguments: [String: Any], completion: @escaping (Result<Any?, Failure>) -> Void) {
        whenReady { [weak self] in
            guard let webView = self?.webView else { return completion(.failure(.page("canvas page unavailable"))) }
            webView.callAsyncJavaScript(body, arguments: arguments, in: nil, in: .page) { result in
                switch result {
                case .success(let value):
                    completion(.success(value))
                case .failure(let error):
                    let message = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
                        ?? error.localizedDescription
                    completion(.failure(.page(message)))
                }
            }
        }
    }

    private func whenReady(_ work: @escaping () -> Void) {
        if ready { return work() }
        waiting.append(work)
        guard webView == nil else { return }
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(CanvasSchemeHandler(), forURLScheme: CanvasSchemeHandler.scheme)
        config.userContentController.add(WeakScriptHandler(self), name: "seahelmCanvas")
        let frame = NSRect(x: 0, y: 0, width: 1200, height: 900)
        let view = WKWebView(frame: frame, configuration: config)
        view.navigationDelegate = self
        let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        self.window = window
        webView = view
        var url = URLComponents(url: CanvasSchemeHandler.indexURL, resolvingAgainstBaseURL: false)!
        url.queryItems = [URLQueryItem(name: "headless", value: "1")]
        view.load(URLRequest(url: url.url!))
        // A page that never says it is ready (no canvas in this build)
        // answers what waits rather than leaving it hanging.
        DispatchQueue.main.asyncAfter(deadline: .now() + 20) { [weak self] in
            guard let self, !self.ready, !self.waiting.isEmpty else { return }
            self.failAll()
        }
    }

    private func failAll() {
        let pending = waiting
        waiting = []
        webView = nil
        window = nil
        ready = false
        // `run` sees no web view and answers with a failure.
        pending.forEach { $0() }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let type = body["type"] as? String else { return }
        switch type {
        case "ready":
            ready = true
            let pending = waiting
            waiting = []
            pending.forEach { $0() }
        case "missing":
            failAll()
        default:
            break
        }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        failAll()
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        decisionHandler(action.request.url?.scheme == CanvasSchemeHandler.scheme ? .allow : .cancel)
    }
}

/// `WKUserContentController` holds its handlers strongly.
private final class WeakScriptHandler: NSObject, WKScriptMessageHandler {
    weak var target: WKScriptMessageHandler?
    init(_ target: WKScriptMessageHandler) { self.target = target }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(controller, didReceive: message)
    }
}
