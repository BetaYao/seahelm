import Foundation

/// Antigravity CLI (`agy`) asks "Do you trust the contents of this project?"
/// the first time it starts in a directory and records trusted paths in
/// `~/.gemini/antigravity-cli/settings.json` (`trustedWorkspaces`). Unlike
/// Claude Code, Antigravity does not inherit trust from a git repository's
/// main checkout to sibling worktrees, so seahelm propagates trust for
/// worktrees it creates.
enum AntigravityTrust {
    static var defaultSettingsURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".gemini/antigravity-cli/settings.json")
    }

    /// Mark `dirPath` trusted in `~/.gemini/antigravity-cli/settings.json`.
    /// No-op when `~/.gemini/antigravity-cli` does not exist.
    static func trust(_ dirPath: String) {
        do {
            try trustIn(file: defaultSettingsURL, dirPath: dirPath)
        } catch {
            NSLog("[AntigravityTrust] Failed to trust \(dirPath): \(error)")
        }
    }

    /// If `sourceRepoPath` (or an ancestor) is already trusted in
    /// `~/.gemini/antigravity-cli/settings.json`, also mark `worktreePath` trusted.
    static func inheritTrust(from sourceRepoPath: String, to worktreePath: String) {
        do {
            try inheritTrustIn(file: defaultSettingsURL, from: sourceRepoPath, to: worktreePath)
        } catch {
            NSLog("[AntigravityTrust] Failed to inherit trust from \(sourceRepoPath) to \(worktreePath): \(error)")
        }
    }

    static func trustIn(file: URL, dirPath: String) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: file.path)
        var root: [String: Any]
        if existed {
            let data = try Data(contentsOf: file)
            guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                return
            }
            root = obj
        } else {
            let parent = file.deletingLastPathComponent()
            var isDir: ObjCBool = false
            guard fm.fileExists(atPath: parent.path, isDirectory: &isDir), isDir.boolValue else {
                return
            }
            root = [:]
        }

        let entry = normalizedStoragePath(dirPath)
        guard !entry.isEmpty else { return }

        var list: [String]
        if let existing = root["trustedWorkspaces"] {
            guard let arr = existing as? [String] else { return }
            list = arr
        } else {
            list = []
        }

        let variants = pathVariants(dirPath)
        if list.contains(where: { item in variants.contains(where: { samePath(item, $0) }) }) {
            return
        }

        list.append(entry)
        root["trustedWorkspaces"] = list
        try writeAtomically(root, to: file, existed: existed)
    }

    static func inheritTrustIn(file: URL, from sourceRepoPath: String, to worktreePath: String) throws {
        guard FileManager.default.fileExists(atPath: file.path) else { return }
        let data = try Data(contentsOf: file)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let list = root["trustedWorkspaces"] as? [String]
        else {
            return
        }
        let sourceVariants = pathVariants(sourceRepoPath)
        let sourceTrusted = list.contains { trusted in
            sourceVariants.contains { pathContains(trusted, $0) }
        }
        guard sourceTrusted else { return }
        try trustIn(file: file, dirPath: worktreePath)
    }

    private static func writeAtomically(_ root: [String: Any], to file: URL, existed: Bool) throws {
        let data = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        let tmp = file.deletingLastPathComponent()
            .appendingPathComponent("\(file.lastPathComponent).seahelm-\(ProcessInfo.processInfo.processIdentifier)")
        try data.write(to: tmp)
        let fm = FileManager.default
        if existed, let attrs = try? fm.attributesOfItem(atPath: file.path), let perms = attrs[.posixPermissions] {
            try? fm.setAttributes([.posixPermissions: perms], ofItemAtPath: tmp.path)
        } else {
            try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: tmp.path)
        }
        _ = try fm.replaceItemAt(file, withItemAt: tmp)
    }

    static func normalizedStoragePath(_ path: String) -> String {
        let resolved = URL(fileURLWithPath: path).resolvingSymlinksInPath().path
        return trimTrailingSlash(resolved)
    }

    private static func pathVariants(_ path: String) -> [String] {
        let raw = trimTrailingSlash(path)
        let resolved = normalizedStoragePath(path)
        return raw == resolved ? [raw] : [raw, resolved]
    }

    private static func trimTrailingSlash(_ path: String) -> String {
        var s = path
        while s.count > 1 && s.hasSuffix("/") {
            s.removeLast()
        }
        return s
    }

    private static func samePath(_ a: String, _ b: String) -> Bool {
        trimTrailingSlash(a) == trimTrailingSlash(b)
    }

    private static func pathContains(_ dir: String, _ path: String) -> Bool {
        let d = trimTrailingSlash(dir)
        let p = trimTrailingSlash(path)
        return p == d || (p.hasPrefix(d) && p.dropFirst(d.count).hasPrefix("/"))
    }
}
