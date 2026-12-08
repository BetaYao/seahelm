import Foundation

/// Ensures Antigravity CLI's (`agy`) global hooks file,
/// `~/.gemini/config/hooks.json`, forwards its lifecycle events into seahelm
/// through the seahelm-hook bridge. The file maps a hook's *name* to its
/// events, so seahelm owns exactly one entry, `seahelm`, rewritten whole when
/// it is not as required; every other name is the user's and stays as it is.
/// A file that is not a JSON object is left alone. Mirrors seahelm-core-hooks'
/// `install/antigravity.rs`.
///
/// `PreToolUse` is not wired: Antigravity reads that hook's stdout as a
/// permission decision it requires, and the bridge prints nothing there.
enum AntigravityHooksSetup {

    static let entryName = "seahelm"

    /// The events seahelm listens to. SessionStart is also where the
    /// `::seahelm-suggest::` guidance goes in.
    static let requiredEvents = ["SessionStart", "PreInvocation", "PostToolUse", "Stop"]

    /// Seconds Antigravity waits on the bridge, which gives up well before.
    private static let timeoutSeconds = 10

    static func requiredEntry(command: String = "\(SeahelmHookInstaller.scriptPath()) antigravity") -> [String: Any] {
        let handler: [String: Any] = ["type": "command", "command": command, "timeout": timeoutSeconds]
        var entry: [String: Any] = [:]
        for event in requiredEvents {
            // Tool events take matcher groups, the rest a flat handler list.
            entry[event] = event.hasSuffix("ToolUse")
                ? [["matcher": "*", "hooks": [handler]]]
                : [handler]
        }
        return entry
    }

    /// Check and patch `~/.gemini/config/hooks.json` on app launch. Nothing is
    /// written for a user with no `~/.gemini` at all (no Antigravity).
    /// Returns true when the file is in the required state afterwards.
    @discardableResult
    static func ensureHooksConfigured() -> Bool {
        let gemini = NSString("~/.gemini").expandingTildeInPath
        guard FileManager.default.fileExists(atPath: gemini) else { return true }
        return ensureHooksJSON(at: URL(fileURLWithPath: gemini).appendingPathComponent("config/hooks.json"))
    }

    /// Test seam: identical logic against an arbitrary file.
    @discardableResult
    static func ensureHooksJSONForTests(at url: URL, command: String) -> Bool {
        ensureHooksJSON(at: url, required: requiredEntry(command: command))
    }

    private static func ensureHooksJSON(at url: URL, required: [String: Any]? = nil) -> Bool {
        let required = required ?? requiredEntry()
        var root: [String: Any] = [:]
        if let data = try? Data(contentsOf: url),
           !String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            guard let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                NSLog("[AntigravityHooksSetup] \(url.path) is not a JSON object; left alone")
                return false
            }
            root = json
        }
        if let current = root[entryName] as? [String: Any],
           NSDictionary(dictionary: current).isEqual(to: required) {
            return true
        }
        root[entryName] = required
        do {
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let data = try JSONSerialization.data(
                withJSONObject: root, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
            try data.write(to: url, options: .atomic)
            NSLog("[AntigravityHooksSetup] Updated \(url.path)")
            return true
        } catch {
            NSLog("[AntigravityHooksSetup] Failed to write hooks.json: \(error)")
            return false
        }
    }
}
