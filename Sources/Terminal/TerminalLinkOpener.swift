import AppKit

/// Carries out the verdict `TerminalLinkPolicy` reaches for a link action, so
/// nothing else in the app has to re-implement the safety rules or the modal
/// confirmations behind them.
enum TerminalLinkOpener {
    /// Opens a web URL in the Browser column; false when there is none to
    /// open it in (no worktree selected), and the system browser takes it.
    /// Set by the window once the dashboard is up.
    static var browserRouter: ((URL) -> Bool)?
    /// Whether the router would take a link now (a worktree is selected).
    static var browserAvailable: (() -> Bool)?

    /// Handle the link action libghostty just reported.
    ///
    /// Always reported as handled. Returning false makes libghostty fall back to
    /// its own unrestricted `open` spawn — and on macOS that fallback fails
    /// closed for OSC 8 targets (`ghostty/src/os/open.zig`), which is how those
    /// links used to sit there silently doing nothing.
    @discardableResult
    static func handle(origin: TerminalLinkOrigin, raw: String) -> Bool {
        let decision = TerminalLinkPolicy.decide(origin: origin, raw: raw)
        // Read with the click, not a turn later.
        let invert = NSEvent.modifierFlags.contains(.option)
        // Actions arrive on libghostty's thread; NSWorkspace and NSAlert are
        // main-thread only.
        DispatchQueue.main.async { perform(decision, invert: invert) }
        return true
    }

    /// Open an already-parsed URL the user pointed at, e.g. from the pane's
    /// context menu; `invert` swaps where a web link goes (its ⌥ alternate).
    static func open(_ url: URL, invert: Bool = false) {
        DispatchQueue.main.async {
            perform(TerminalLinkPolicy.decide(origin: .visibleText, raw: url.absoluteString), invert: invert)
        }
    }

    /// Where `url` would open from the terminal, for menu titles.
    static func route(for url: URL, invert: Bool) -> TerminalLinkRoute {
        browserRouter != nil && browserAvailable?() != false
            ? TerminalLinkRoute.decide(url: url, invert: invert)
            : .system
    }

    private static func perform(_ decision: TerminalLinkDecision, invert: Bool) {
        switch decision {
        case .open(let url):
            if TerminalLinkRoute.decide(url: url, invert: invert) == .browser,
               browserRouter?(url) == true { return }
            guard !NSWorkspace.shared.open(url) else { return }
            alert(
                title: "Could not open link",
                detail: UntrustedURL(url.absoluteString).displayString,
                buttons: ["OK"]
            )

        case .confirm(let url):
            let response = alert(
                title: "Open this link?",
                detail: """
                    \(UntrustedURL(url.absoluteString).displayString)

                    This hands the link to whichever application claims the "\(url.scheme ?? "")" scheme.
                    """,
                buttons: ["Open", "Cancel"]
            )
            if response == .alertFirstButtonReturn {
                NSWorkspace.shared.open(url)
            }

        case .deny(let reason):
            alert(title: "Link blocked", detail: reason, buttons: ["OK"])

        case .ignore:
            break
        }
    }

    @discardableResult
    private static func alert(title: String, detail: String, buttons: [String]) -> NSApplication.ModalResponse {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        for button in buttons {
            alert.addButton(withTitle: button)
        }
        return alert.runModal()
    }
}
