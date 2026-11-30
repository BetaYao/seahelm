import AppKit
import SwiftUI
import WebKit

/// A page card in the island: the page the pane's agent drew (`seahelm card
/// show`), in place of the timeline, with a way back, Skip, and the card's
/// fallback options (docs/superpowers/specs/2026-11-29-page-cards-design.md).
///
/// The page runs in a `WKWebView` that can reach nothing: a CSP with
/// `default-src 'none'` opens the document, no navigation is allowed past
/// it, no window can open, and its data store is not persistent. What the
/// user does in it (`seahelm.act(name, data)`) goes to the core as
/// `cards.answer {id, action, data}` — only within a second of a real click
/// or key press in this view, so a page cannot act on its own.
struct IslandPageView: View {
    let card: Card
    let sourceLabel: String
    let language: IslandLanguage
    let height: CGFloat
    let onBack: () -> Void
    let onSkip: () -> Void
    let onOption: (String) -> Void
    let onEngage: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                HStack(spacing: 4) {
                    Image(systemName: "chevron.left").font(.system(size: 9, weight: .bold))
                    Text(language.isChinese ? "时间线" : "Timeline").font(.system(size: 10.5, weight: .medium))
                }
                .foregroundStyle(.white.opacity(0.6))
                .contentShape(Rectangle())
                .onTapGesture(perform: onBack)
                .accessibilityIdentifier("island.page.back")
                Text(card.page?.title ?? card.message)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.white.opacity(0.92))
                    .lineLimit(1)
                if !sourceLabel.isEmpty {
                    Text(sourceLabel)
                        .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(.white.opacity(0.55))
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                Text(language.isChinese ? "跳过" : "Skip")
                    .font(.system(size: 10.5))
                    .foregroundStyle(.white.opacity(0.45))
                    .contentShape(Rectangle())
                    .onTapGesture(perform: onSkip)
                    .accessibilityIdentifier("island.page.skip")
            }
            PageWebView(card: card, onEngage: onEngage)
                .frame(height: max(160, height - (card.options.isEmpty ? 34 : 74)))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color.white.opacity(0.03)))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color.white.opacity(0.08), lineWidth: 1))
                .accessibilityIdentifier("island.page.\(card.id)")
            if !card.options.isEmpty {
                HStack(spacing: 6) {
                    ForEach(Array(card.labels.enumerated()), id: \.offset) { _, label in
                        Text(label)
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.white.opacity(0.85))
                            .lineLimit(1)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(Capsule().fill(Color.white.opacity(0.08)))
                            .contentShape(Capsule())
                            // onTapGesture, not Button: a Button in this
                            // non-activating panel spends the click on focus.
                            .onTapGesture { onOption(label) }
                    }
                    Spacer(minLength: 0)
                }
            }
        }
    }
}

/// The page's own document: the CSP and the `seahelm` runtime ahead of the
/// agent's HTML. The same API as seahelm-web's `page-card.js`, posting
/// through WebKit's message handler instead of `parent.postMessage`.
enum PageDocument {
    static let csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
        + "img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'; base-uri 'none'"

    /// seahelm's look under the agent's own CSS, in the island's colours:
    /// plain elements sit on the island's dark surface, `--sh-*` are there
    /// to use, and a cascade layer lets anything the page styles itself win.
    /// The web's copy is `baseCss` in clients/seahelm-web/page-card.js; keep
    /// the rules alike.
    static let baseCSS = """
        @layer seahelm{:root{color-scheme:dark;--sh-bg:transparent;--sh-panel:rgba(255,255,255,.06);\
        --sh-panel-2:rgba(255,255,255,.10);--sh-border:rgba(255,255,255,.14);--sh-fg:rgba(255,255,255,.92);\
        --sh-muted:rgba(255,255,255,.55);--sh-accent:#1fc8da;--sh-accent-ink:rgba(0,0,0,.88);--sh-danger:#ff6961;\
        --sh-radius:10px;--sh-pad:12px;--sh-font:-apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;\
        --sh-mono:ui-monospace,SFMono-Regular,Menlo,monospace}
        html,body{margin:0;background:var(--sh-bg);color:var(--sh-fg);font:13px/1.45 var(--sh-font);-webkit-font-smoothing:antialiased}
        body{padding:var(--sh-pad)}
        h1,h2,h3,h4{margin:0 0 .5em;font-weight:600;line-height:1.25}h1{font-size:18px}h2{font-size:16px}h3{font-size:14px}h4{font-size:13px}
        p{margin:0 0 .6em}small,.muted{color:var(--sh-muted)}a{color:var(--sh-accent)}
        button{font:inherit;color:var(--sh-fg);background:var(--sh-panel-2);border:1px solid var(--sh-border);border-radius:8px;padding:6px 12px;cursor:pointer}
        button:hover{border-color:var(--sh-accent)}
        button.primary,button[type=submit]{background:var(--sh-accent);color:var(--sh-accent-ink);border-color:transparent;font-weight:600}
        input,textarea,select{font:inherit;color:var(--sh-fg);background:var(--sh-panel);border:1px solid var(--sh-border);border-radius:8px;padding:6px 8px;box-sizing:border-box}
        input:focus,textarea:focus,select:focus{outline:none;border-color:var(--sh-accent)}
        input[type=checkbox],input[type=radio]{accent-color:var(--sh-accent)}
        table{border-collapse:collapse;width:100%}th,td{border-bottom:1px solid var(--sh-border);padding:6px 8px;text-align:left}th{color:var(--sh-muted);font-weight:500}
        code,pre{font-family:var(--sh-mono);font-size:12px}pre{background:var(--sh-panel);padding:8px;border-radius:8px;overflow:auto}
        hr{border:0;border-top:1px solid var(--sh-border)}
        .card{background:var(--sh-panel);border:1px solid var(--sh-border);border-radius:var(--sh-radius);padding:12px}
        .card.selected,.card:hover{border-color:var(--sh-accent)}}
        """

    static func runtime(state: String) -> String {
        """
        (function(){
          var state = \(state); var subs = [];
          function post(m){ try { window.webkit.messageHandlers.seahelm.postMessage(m); } catch (e) {} }
          window.seahelm = {
            get state(){ return state; },
            onState: function(fn){ if (typeof fn !== 'function') return; subs.push(fn); try { fn(state); } catch (e) {} },
            act: function(name, data){ post({ type: 'act', name: String(name), data: JSON.stringify(data === undefined ? null : data) }); },
            resize: function(h){}
          };
          window.__seahelmSetState = function(s){
            state = s;
            for (var i = 0; i < subs.length; i++) { try { subs[i](state); } catch (err) {} }
          };
        })();
        """
    }

    /// JSON text safe inside a `<script>`.
    static func scriptJSON(_ value: Any?) -> String {
        guard let value, !(value is NSNull),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]),
              let text = String(data: data, encoding: .utf8) else { return "null" }
        return text.replacingOccurrences(of: "<", with: "\\u003c")
            .replacingOccurrences(of: "\u{2028}", with: "\\u2028")
            .replacingOccurrences(of: "\u{2029}", with: "\\u2029")
    }

    static func build(html: String, state: Any?) -> String {
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"\(csp)\">"
            + "<meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">"
            + "<style>\(baseCSS)</style>"
            + "<script>\(runtime(state: scriptJSON(state)))</script>"
            + html
    }

    /// `(name, data)` when an action message may go to the core: a short
    /// name, data under 64 KB, and a real user event in the view within the
    /// last second (`sinceUserEvent`), at most 5 in any second.
    static func accept(_ body: Any, sinceUserEvent: TimeInterval, recent: [Date], now: Date = Date()) -> (String, Any)? {
        guard let m = body as? [String: Any], m["type"] as? String == "act" else { return nil }
        let name = (m["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, name.count <= 64,
              name.unicodeScalars.allSatisfy({ !CharacterSet.controlCharacters.contains($0) }) else { return nil }
        let raw = m["data"] as? String ?? "null"
        guard raw.utf8.count <= 64 * 1024,
              let data = try? JSONSerialization.jsonObject(with: Data(raw.utf8), options: [.fragmentsAllowed]) else { return nil }
        guard sinceUserEvent >= 0, sinceUserEvent < 1 else { return nil }
        guard recent.filter({ now.timeIntervalSince($0) < 1 }).count < 5 else { return nil }
        return (name, data)
    }
}

/// A `WKWebView` that takes the first click in the island's panel, makes the
/// panel key so it can be typed into, and remembers when the user last
/// clicked or typed in it.
final class PageWebKitView: WKWebView {
    private(set) var lastUserEvent: Date = .distantPast
    var onEngage: (() -> Void)?

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override var needsPanelToBecomeKey: Bool { true }

    private func touched() {
        lastUserEvent = Date()
        onEngage?()
    }

    override func mouseDown(with event: NSEvent) {
        touched()
        window?.makeKey()
        super.mouseDown(with: event)
    }

    override func mouseUp(with event: NSEvent) {
        lastUserEvent = Date()
        super.mouseUp(with: event)
    }

    override func keyDown(with event: NSEvent) {
        touched()
        super.keyDown(with: event)
    }
}

struct PageWebView: NSViewRepresentable {
    let card: Card
    let onEngage: () -> Void

    func makeCoordinator() -> PageHost { PageHost() }

    func makeNSView(context: Context) -> PageWebKitView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.userContentController.add(context.coordinator, name: "seahelm")
        let view = PageWebKitView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.setValue(false, forKey: "drawsBackground")
        view.onEngage = onEngage
        context.coordinator.webView = view
        context.coordinator.show(card)
        return view
    }

    func updateNSView(_ view: PageWebKitView, context: Context) {
        view.onEngage = onEngage
        context.coordinator.show(card)
    }

    static func dismantleNSView(_ view: PageWebKitView, coordinator: PageHost) {
        view.configuration.userContentController.removeScriptMessageHandler(forName: "seahelm")
        coordinator.webView = nil
    }
}

/// Loads a page card into its web view, keeps it current, and sends what
/// the user does in it to the core.
final class PageHost: NSObject, WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate {
    weak var webView: PageWebKitView?
    private var cardID: String?
    private var rev: Int?
    private var stateRev: Int?
    private var fetching = false
    private var sent: [Date] = []

    /// The card as the list has it now: load the page, or post new state in.
    func show(_ card: Card) {
        guard let page = card.page else { return }
        if card.id != cardID { cardID = card.id; rev = nil; stateRev = nil }
        guard rev != page.rev || stateRev != page.stateRev, !fetching else { return }
        fetching = true
        let id = card.id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = CoreSocketClient.call("cards.page", ["id": id])
            DispatchQueue.main.async {
                guard let self else { return }
                self.fetching = false
                guard self.cardID == id, case .success(let r) = result else { return }
                self.apply(r)
            }
        }
    }

    private func apply(_ r: [String: Any]) {
        guard let webView else { return }
        let newRev = r["rev"] as? Int ?? 0
        let newStateRev = r["state_rev"] as? Int ?? 0
        if rev != newRev {
            webView.loadHTMLString(PageDocument.build(html: r["html"] as? String ?? "", state: r["state"]), baseURL: nil)
        } else if stateRev != newStateRev {
            webView.evaluateJavaScript("window.__seahelmSetState && window.__seahelmSetState(\(PageDocument.scriptJSON(r["state"])))")
        }
        rev = newRev
        stateRev = newStateRev
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let webView, message.webView === webView, let id = cardID else { return }
        let now = Date()
        guard let (name, data) = PageDocument.accept(message.body, sinceUserEvent: now.timeIntervalSince(webView.lastUserEvent),
                                                     recent: sent, now: now) else { return }
        sent = (sent + [now]).filter { now.timeIntervalSince($0) < 1 }
        DispatchQueue.global(qos: .userInitiated).async {
            if case .failure(let e) = CoreSocketClient.call("cards.answer", ["id": id, "action": name, "data": data]) {
                NSLog("[page] action \(name) on \(id) failed: \(e)")
            }
        }
    }

    /// The document is the only thing this view ever shows: links and
    /// redirects go nowhere.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let initial = action.navigationType == .other && (action.request.url?.absoluteString ?? "about:blank").hasPrefix("about:")
        decisionHandler(initial ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        nil
    }
}
