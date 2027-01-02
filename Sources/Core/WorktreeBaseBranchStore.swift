import Foundation

/// Persists the branch a worktree was created from, keyed by worktree path.
///
/// git does not record this: `git worktree add -b B <path> A` leaves no trace
/// that `A` was the base, and `-b` off a local branch sets no upstream either.
/// So a worktree stacked on another agent's branch is indistinguishable from
/// one cut off main — which is why the diff base used to be guessed from a
/// fixed list of trunk names, and why a stacked worktree showed the branch
/// below it as its own work.
///
/// seahelm does know: the user picked the base in the new-branch dialog. This
/// just remembers it. Stored as JSON alongside config.json
/// (`~/.config/seahelm/worktree-bases.json`).
final class WorktreeBaseBranchStore {
    static let shared = WorktreeBaseBranchStore()

    private let store = PersistedStringMap(fileName: "worktree-bases.json")

    private init() {}

    /// The branch this worktree was cut from, if seahelm created it.
    func baseBranch(forWorktree path: String) -> String? {
        guard let value = store[path]?.trimmingCharacters(in: .whitespacesAndNewlines),
              !value.isEmpty else { return nil }
        return value
    }

    /// Record the base at creation time.
    func set(_ baseBranch: String, forWorktree path: String) {
        let trimmed = baseBranch.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        store.set(trimmed, forKey: path)
    }

    /// Forget a deleted worktree, so a later worktree at the same path does not
    /// inherit its base.
    func forget(worktreePath path: String) {
        store.remove(forKey: path)
    }
}

/// Resolves per-project default base branches from `project_base_branches` in
/// `~/.config/seahelm/config.json`, falling back to `origin/HEAD`, then
/// `main` / `master`.
final class ProjectBaseBranchStore {
    static let shared = ProjectBaseBranchStore()

    private let lock = NSLock()
    private var cachedMtime: Date?
    private var cachedMap: [String: String] = [:]

    private init() {}

    func invalidateCache() {
        lock.lock()
        cachedMtime = nil
        cachedMap = [:]
        lock.unlock()
    }

    static func stripOrigin(_ ref: String) -> String {
        let trimmed = ref.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("origin/") ? String(trimmed.dropFirst("origin/".count)) : trimmed
    }

    private static func normalizePath(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 1 else { return trimmed }
        return trimmed.hasSuffix("/") ? String(trimmed.dropLast()) : trimmed
    }

    /// Pure lookup seam for tests.
    static func configuredBase(from map: [String: String], forRepo repoPath: String) -> String? {
        let want = normalizePath(repoPath)
        guard !want.isEmpty else { return nil }
        let wantStd = normalizePath(URL(fileURLWithPath: want).standardizedFileURL.resolvingSymlinksInPath().path)
        for (key, value) in map {
            let clean = stripOrigin(value)
            guard !clean.isEmpty else { continue }
            let normKey = normalizePath(key)
            if normKey == want || normKey == wantStd {
                return clean
            }
            let keyStd = normalizePath(URL(fileURLWithPath: normKey).standardizedFileURL.resolvingSymlinksInPath().path)
            if keyStd == wantStd {
                return clean
            }
        }
        return nil
    }

    private func loadMap() -> [String: String] {
        let path = Config.configPath
        let mtime = (try? FileManager.default.attributesOfItem(atPath: path.path)[.modificationDate]) as? Date
        lock.lock()
        if let mtime, mtime == cachedMtime {
            let result = cachedMap
            lock.unlock()
            return result
        }
        lock.unlock()

        var map: [String: String] = [:]
        if let data = try? Data(contentsOf: path),
           let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let raw = root["project_base_branches"] as? [String: String] {
            map = raw
        }

        lock.lock()
        cachedMtime = mtime
        cachedMap = map
        lock.unlock()
        return map
    }

    /// Resolves a worktree path back to its main repository checkout root.
    static func mainRepoPath(for worktreeOrRepo: String) -> String {
        let clean = normalizePath(worktreeOrRepo)
        guard !clean.isEmpty,
              let common = GitProcess.run(["rev-parse", "--path-format=absolute", "--git-common-dir"], in: clean)?
                .trimmingCharacters(in: .whitespacesAndNewlines),
              !common.isEmpty else {
            return clean
        }
        let url = URL(fileURLWithPath: common)
        if url.lastPathComponent == ".git" {
            return normalizePath(url.deletingLastPathComponent().path)
        }
        return clean
    }

    /// Fast O(1) lookup for a known main repo root path (no git subprocess;
    /// safe on the main thread during dashboard rendering).
    func configuredBase(forMainRepo repoPath: String) -> String? {
        let map = loadMap()
        guard !map.isEmpty else { return nil }
        return Self.configuredBase(from: map, forRepo: repoPath)
    }

    /// Explicit override from `config.json` `project_base_branches` for a repo
    /// or any of its worktrees. Nil means Auto (`origin/HEAD` → `main` → `master`).
    func configuredBase(forRepoOrWorktree path: String) -> String? {
        let map = loadMap()
        guard !map.isEmpty else { return nil }
        if let direct = Self.configuredBase(from: map, forRepo: path) {
            return direct
        }
        let root = Self.mainRepoPath(for: path)
        if root != Self.normalizePath(path) {
            return Self.configuredBase(from: map, forRepo: root)
        }
        return nil
    }

    /// Branch that `origin/HEAD` points to (e.g. `"dev"`), if configured.
    static func originHeadBranch(in path: String) -> String? {
        guard let raw = GitProcess.run(
            ["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"],
            in: path
        ) else { return nil }
        let name = stripOrigin(raw)
        return (!name.isEmpty && name != "HEAD") ? name : nil
    }

    /// Unified default base branch for a repo:
    /// 1. Explicit `project_base_branches` setting
    /// 2. `origin/HEAD`
    /// 3. `main`, then `master`, then first available branch, then `"main"`
    func defaultBaseBranch(forRepoOrWorktree path: String, branches: [String]) -> String {
        Self.resolveDefaultBase(
            branches: branches,
            configured: configuredBase(forRepoOrWorktree: path),
            originHead: Self.originHeadBranch(in: path)
        )
    }

    static func resolveDefaultBase(
        branches: [String],
        configured: String?,
        originHead: String?
    ) -> String {
        if let cfg = configured.map(stripOrigin), !cfg.isEmpty, branches.contains(cfg) {
            return cfg
        }
        if let oh = originHead.map(stripOrigin), !oh.isEmpty, branches.contains(oh) {
            return oh
        }
        if branches.contains("main") { return "main" }
        if branches.contains("master") { return "master" }
        return branches.first ?? "main"
    }

    /// Whether `branch` is a trunk branch for this repo (protected from
    /// accidental branch deletion and treated as a remote-tracking trunk).
    func isTrunkBranch(_ branch: String, in path: String) -> Bool {
        let clean = Self.stripOrigin(branch)
        guard !clean.isEmpty else { return false }
        if clean == "main" || clean == "master" { return true }
        if let cfg = configuredBase(forRepoOrWorktree: path), cfg == clean { return true }
        if let oh = Self.originHeadBranch(in: path), oh == clean { return true }
        return false
    }

    /// Orders branches for the context menu: common trunk names (`dev`, `main`,
    /// `master`, `develop`) first, then alphabetical.
    static func orderedBranchesForMenu(_ branches: [String]) -> [String] {
        let priority = ["dev", "develop", "main", "master"]
        var seen = Set<String>()
        var unique: [String] = []
        for raw in branches {
            let name = stripOrigin(raw)
            guard !name.isEmpty, !name.contains("HEAD"), seen.insert(name).inserted else { continue }
            unique.append(name)
        }
        return unique.sorted { a, b in
            let ia = priority.firstIndex(of: a)
            let ib = priority.firstIndex(of: b)
            switch (ia, ib) {
            case let (x?, y?): return x < y
            case (_?, nil): return true
            case (nil, _?): return false
            case (nil, nil): return a.localizedCaseInsensitiveCompare(b) == .orderedAscending
            }
        }
    }
}
