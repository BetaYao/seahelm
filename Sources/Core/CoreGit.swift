import Foundation

/// seahelm-core's `git.*` / `fs.*`: what a worktree still has to get into its
/// base, its diff, the fleet row's line counts, its files and their text,
/// answered by the core (`seahelmd/crates/core-git`, `core/src/git_rpc.rs`)
/// rather than read off the disk here. One answer for every client, committed
/// work measured from a merged PR's head whenever the core's PR poll knows
/// one, and the seam a worktree on another machine will come through.
///
/// Each call returns nil when the core cannot answer (not running, a worktree
/// it does not know yet, a timeout): callers then read the disk themselves,
/// as they did before. Blocking; never call on main.
enum CoreGit {
    /// git over a big branch can take seconds on the core's side.
    static let gitTimeout: TimeInterval = 20

    static func branchChanges(worktreePath: String, limit: Int = GitDiff.maxListedChangedFiles) -> GitBranchChanges? {
        guard case .success(let r) = CoreSocketClient.call(
            "git.changes", ["worktree_path": worktreePath, "limit": limit], timeout: gitTimeout) else { return nil }
        return decodeBranchChanges(r)
    }

    static func snapshot(worktreePath: String, limit: Int, selectedPath: String?) -> GitDiffSnapshot? {
        var params: [String: Any] = ["worktree_path": worktreePath, "limit": limit]
        if let selectedPath { params["path"] = selectedPath }
        guard case .success(let r) = CoreSocketClient.call("git.diff", params, timeout: gitTimeout) else { return nil }
        return decodeSnapshot(r)
    }

    static func stats(worktreePath: String) -> WorktreeGitStats? {
        guard case .success(let r) = CoreSocketClient.call(
            "git.stats", ["worktree_path": worktreePath], timeout: gitTimeout) else { return nil }
        return decodeStats(r)
    }

    static func list(root: String, showHidden: Bool) -> [WorktreePathEntry]? {
        guard case .success(let r) = CoreSocketClient.call(
            "fs.list", ["root": root, "show_hidden": showHidden], timeout: 30) else { return nil }
        return decodeEntries(r)
    }

    /// What `fs.read` found at a path.
    enum Read: Equatable {
        case text(String)
        /// Binary, over the size asked for, or not there: nothing to show as text.
        case unreadable
    }

    static func read(path: String, maxBytes: Int) -> Read? {
        guard case .success(let r) = CoreSocketClient.call(
            "fs.read", ["path": path, "max_bytes": maxBytes], timeout: 10) else { return nil }
        return decodeRead(r)
    }

    /// One entry of `fs.dir`: a name in the directory asked about.
    struct DirEntry: Equatable {
        let name: String
        let isDirectory: Bool
    }

    /// The entries of one directory, unsorted, as the Files tree expands it.
    static func dir(path: String, showHidden: Bool) -> [DirEntry]? {
        guard case .success(let r) = CoreSocketClient.call(
            "fs.dir", ["path": path, "show_hidden": showHidden], timeout: 10) else { return nil }
        return decodeDir(r)
    }

    /// How a write the Files tree asked the core for went.
    enum WriteOutcome: Equatable {
        /// Done; the path it made, when it made one.
        case done(String?)
        /// The filesystem said no (the name is taken, the file is gone): show
        /// the message, and do not try the write again here.
        case refused(String)
        /// The core cannot do it (not running, a path it does not know): the
        /// caller does the write itself.
        case unavailable
    }

    /// seahelm-core's code for a write the filesystem refused (`git_rpc.rs`).
    static let fsRefused = -32060

    static func createFile(path: String, text: String = "") -> WriteOutcome {
        write("fs.create", ["path": path, "kind": "file", "text": text])
    }

    static func createDirectory(path: String) -> WriteOutcome {
        write("fs.create", ["path": path, "kind": "dir"])
    }

    static func rename(from: String, to: String) -> WriteOutcome {
        write("fs.rename", ["from": from, "to": to])
    }

    /// A copy beside it, named as Finder names one; `.done` carries its path.
    static func duplicate(path: String) -> WriteOutcome {
        write("fs.duplicate", ["path": path])
    }

    static func trash(path: String) -> WriteOutcome {
        write("fs.trash", ["path": path])
    }

    private static func write(_ method: String, _ params: [String: Any]) -> WriteOutcome {
        writeOutcome(CoreSocketClient.call(method, params, timeout: 15))
    }

    // MARK: - Wire shapes (pure, tested against recorded JSON)

    static func writeOutcome(_ result: Result<[String: Any], CoreSocketClient.Failure>) -> WriteOutcome {
        switch result {
        case .success(let r): return .done(r["path"] as? String)
        case .failure(.rpc(let code, let message)) where code == fsRefused: return .refused(message)
        case .failure: return .unavailable
        }
    }

    static func decodeDir(_ r: [String: Any]) -> [DirEntry]? {
        guard let rows = r["entries"] as? [[String: Any]] else { return nil }
        return rows.compactMap { row in
            guard let name = row["name"] as? String, !name.isEmpty else { return nil }
            return DirEntry(name: name, isDirectory: row["dir"] as? Bool ?? false)
        }
    }

    static func decodeFile(_ d: [String: Any]) -> GitChangedFile? {
        guard let path = d["path"] as? String, let stage = stage(d["stage"] as? String) else { return nil }
        return GitChangedFile(
            path: path,
            oldPath: d["old_path"] as? String,
            status: DiffFile.FileStatus(rawValue: d["status"] as? String ?? "") ?? .unknown,
            stage: stage)
    }

    static func stage(_ raw: String?) -> GitChangeStage? {
        switch raw {
        case "staged": return .staged
        case "unstaged": return .unstaged
        case "untracked": return .untracked
        case "committed": return .committed
        default: return nil
        }
    }

    static func decodeBasis(_ d: [String: Any]?) -> GitChangesBasis? {
        guard let d, let kind = d["kind"] as? String else { return nil }
        switch kind {
        case "working_tree":
            return .workingTree
        case "merge_result":
            guard let base = d["base_ref"] as? String else { return nil }
            return .mergeResult(baseRef: base)
        case "since_merged_pr":
            guard let base = d["base_ref"] as? String, let pr = d["pr"] as? [String: Any],
                  let number = pr["number"] as? Int, let sha = pr["head_sha"] as? String else { return nil }
            return .sinceMergedPR(MergedPRHead(number: number, headSHA: sha), baseRef: base)
        default:
            return nil
        }
    }

    static func decodeBranchChanges(_ r: [String: Any]) -> GitBranchChanges? {
        guard let basis = decodeBasis(r["basis"] as? [String: Any]),
              let rows = r["files"] as? [[String: Any]] else { return nil }
        let files = rows.compactMap(decodeFile)
        return GitBranchChanges(
            basis: basis,
            files: files,
            totalCount: r["total_count"] as? Int ?? files.count,
            conflictedPaths: Set(r["conflicted_paths"] as? [String] ?? []),
            diffAnchor: r["diff_anchor"] as? String,
            fetchedAt: (r["fetched_at"] as? Double).map(Date.init(timeIntervalSince1970:)))
    }

    static func decodeSnapshot(_ r: [String: Any]) -> GitDiffSnapshot? {
        guard let rows = r["files"] as? [[String: Any]], let parts = r["parts"] as? [[String: Any]] else { return nil }
        let changed = rows.compactMap(decodeFile)
        let files = parts.flatMap { part -> [DiffFile] in
            guard let text = part["text"] as? String, let stage = stage(part["stage"] as? String) else { return [] }
            return GitDiff.parseDiff(text, stage: stage)
        }
        return GitDiffSnapshot(changedFiles: changed, files: files, totalChangedFileCount: r["total_count"] as? Int)
    }

    static func decodeStats(_ r: [String: Any]) -> WorktreeGitStats? {
        guard let added = r["added"] as? Int, let removed = r["removed"] as? Int else { return nil }
        return WorktreeGitStats(added: added, removed: removed, ahead: r["ahead"] as? Int, behind: r["behind"] as? Int)
    }

    static func decodeEntries(_ r: [String: Any]) -> [WorktreePathEntry]? {
        guard let rows = r["entries"] as? [[String: Any]] else { return nil }
        return rows.compactMap { row in
            guard let path = row["path"] as? String else { return nil }
            return WorktreePathEntry(relativePath: path, isDirectory: row["dir"] as? Bool ?? false)
        }
    }

    static func decodeRead(_ r: [String: Any]) -> Read? {
        switch r["kind"] as? String {
        case "text": return (r["text"] as? String).map(Read.text)
        case "binary", "too_large", "missing": return .unreadable
        default: return nil
        }
    }
}
