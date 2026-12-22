import Foundation

/// Ensures Grok's `~/.grok/hooks/seahelm.json` forwards agent lifecycle events
/// into seahelm via the seahelm-hook bridge. Native matcher groups, not
/// Cursor's `hooks.json` entries (`cursor_hook_entries` is off by default).
/// Merges non-destructively: user-owned entries are preserved, and a stale
/// seahelm-owned command is upgraded in place.
enum GrokHooksSetup {

    /// Hook events seahelm requires. Grok has no `CwdChanged`.
    static let requiredEvents = [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "Stop",
        "StopFailure",
        "SubagentStart",
        "SubagentStop",
        "Notification",
    ]

    /// The `grok` argument tags every payload with its source. Grok's TUI is
    /// often launched as `agent`, the same name Cursor uses, so the receiving
    /// side cannot guess from the process.
    private static func hookEntry() -> [String: Any] {
        [
            "type": "command",
            "command": "\(SeahelmHookInstaller.scriptPath()) grok",
        ]
    }

    static func isSeahelmManaged(_ entry: Any?) -> Bool {
        guard let entry, let data = try? JSONSerialization.data(withJSONObject: entry),
              let s = String(data: data, encoding: .utf8) else { return false }
        return s.contains("/webhook") || s.contains("seahelm-hook")
    }

    static func entriesEqual(_ a: Any?, _ b: Any?) -> Bool {
        HookEventMerge.canonical(a) == HookEventMerge.canonical(b)
    }

    /// Pure merge: given the hooks already in seahelm.json, return what they
    /// should become and whether anything moved.
    static func reconcile(existingHooks: [String: Any]) -> (hooks: [String: Any], changed: Bool) {
        var hooks = existingHooks
        var changed = false
        let entry = hookEntry()

        for event in requiredEvents {
            if hooks[event] != nil, hooks[event] as? [[String: Any]] == nil {
                NSLog("[GrokHooksSetup] Skipping \(event): unrecognised shape in seahelm.json")
                continue
            }
            let groups = hooks[event] as? [[String: Any]] ?? []
            if let merged = HookEventMerge.merging(event: groups, entry: entry) {
                hooks[event] = merged
                changed = true
            }
        }
        return (hooks, changed)
    }

    /// Check and patch `~/.grok/hooks/seahelm.json` on app launch.
    /// Returns true when the file is in the required state afterwards.
    @discardableResult
    static func ensureHooksConfigured() -> Bool {
        let path = NSString("~/.grok/hooks/seahelm.json").expandingTildeInPath
        return ensureHooksJSON(at: URL(fileURLWithPath: path))
    }

    /// Test seam: identical logic against an arbitrary file.
    @discardableResult
    static func ensureHooksJSONForTests(at url: URL) -> Bool {
        ensureHooksJSON(at: url)
    }

    private static func ensureHooksJSON(at url: URL) -> Bool {
        try? FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(), withIntermediateDirectories: true)

        var root: [String: Any]
        if let data = try? Data(contentsOf: url),
           let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            root = json
        } else if FileManager.default.fileExists(atPath: url.path) {
            NSLog("[GrokHooksSetup] \(url.path) is not a JSON object; left alone")
            return false
        } else {
            root = [:]
        }

        let existing = root["hooks"] as? [String: Any] ?? [:]
        let (hooks, changed) = reconcile(existingHooks: existing)

        guard changed else { return true }
        root["hooks"] = hooks

        do {
            let data = try JSONSerialization.data(
                withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: url, options: .atomic)
            NSLog("[GrokHooksSetup] Updated \(url.path)")
            return true
        } catch {
            NSLog("[GrokHooksSetup] Failed to write seahelm.json: \(error)")
            return false
        }
    }
}
