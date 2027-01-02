import Foundation

/// Lightweight per-worktree git summary for the dashboard rows: how many lines
/// still have to go into a PR — uncommitted work (against HEAD, including files
/// git does not track yet) plus committed work the base does not have — and
/// ahead/behind vs the branch's upstream.
///
/// The uncommitted part is cheap (`--numstat`, an `ls-files` walk) and re-read
/// on every poll. The committed part is measured as the Changes tab measures
/// files (`GitDiff.committedOutstandingLines`: a merged PR's head, else
/// `git merge-tree`), which costs more, so it is kept per (HEAD, base) commit pair.
struct WorktreeGitStats: Equatable {
    /// Outstanding lines: uncommitted plus committed-not-in-base.
    var added: Int = 0
    var removed: Int = 0
    /// Commits on HEAD not on upstream. `nil` when there is no upstream.
    var ahead: Int?
    /// Commits on upstream not on HEAD. `nil` when there is no upstream.
    var behind: Int?

    var hasDiff: Bool { added > 0 || removed > 0 }
    var hasAheadBehind: Bool { (ahead ?? 0) > 0 || (behind ?? 0) > 0 }
    var isEmpty: Bool { !hasDiff && !hasAheadBehind }
}

enum WorktreeGitStatsProvider {
    private static let gitTimeout: TimeInterval = 5

    /// Wider deadline for the one call that walks the working tree rather than
    /// reading the index. Matches `WorktreeFileIndex`, which pays the same cost.
    private static let listTimeout: TimeInterval = 30

    /// Caps on the untracked pass, so one stray multi-gigabyte file an agent
    /// left behind cannot stall a poll that runs every few seconds. A file over
    /// the per-file ceiling is skipped outright rather than counted in part —
    /// at that size it is a log or an asset, not the work the card is reporting.
    private static let maxUntrackedFiles = 500
    private static let maxUntrackedBytes = 8 << 20
    private static let maxUntrackedFileBytes = 4 << 20

    /// How far git looks for a NUL before calling a blob binary. Mirrored here
    /// so our counts agree with the `-` numstat prints for binary files.
    private static let binarySniffWindow = 8000

    static func stats(worktreePath: String) -> WorktreeGitStats {
        // seahelm-core's answer when it has one (`CoreGit`); the disk here otherwise.
        if let fromCore = CoreGit.stats(worktreePath: worktreePath) { return fromCore }
        return stats(
            worktreePath: worktreePath,
            recordedBase: WorktreeBaseBranchStore.shared.baseBranch(forWorktree: worktreePath),
            projectDefault: ProjectBaseBranchStore.shared.configuredBase(forRepoOrWorktree: worktreePath),
            mergedPRs: MergedPRLookup.shared.mergedPRs
        )
    }

    /// Seam for tests: no store, no GitHub.
    static func stats(
        worktreePath: String,
        recordedBase: String?,
        projectDefault: String? = nil,
        mergedPRs: MergedPRProvider = { _, _, _ in [] }
    ) -> WorktreeGitStats {
        var result = WorktreeGitStats()

        // Added/removed lines vs HEAD (staged + unstaged tracked changes).
        if let numstat = runGit(["diff", "--numstat", "HEAD"], at: worktreePath) {
            let lines = GitDiff.parseNumstat(numstat)
            result.added += lines.added
            result.removed += lines.removed
        }

        // `diff HEAD` sees staged additions but is blind to files git does not
        // track at all — which is the most common shape of agent work, since an
        // agent writes new files and leaves staging to the user. Without this
        // the card reports +0 for a worktree the agent just filled with code.
        result.added += untrackedAddedLines(worktreePath: worktreePath)

        // Committed work the base does not have yet.
        let committed = committedOutstandingLines(
            worktreePath: worktreePath,
            recordedBase: recordedBase,
            projectDefault: projectDefault,
            mergedPRs: mergedPRs
        )
        result.added += committed.added
        result.removed += committed.removed

        // Ahead/behind vs upstream. `left-right` prints "<behind>\t<ahead>".
        // Exits non-zero when no upstream is configured — leave both nil.
        if let counts = runGit(["rev-list", "--count", "--left-right", "@{upstream}...HEAD"], at: worktreePath) {
            let cols = counts.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "\t")
            if cols.count == 2 {
                result.behind = Int(cols[0])
                result.ahead = Int(cols[1])
            }
        }

        return result
    }

    private struct CommittedEntry {
        let key: String
        let lines: (added: Int, removed: Int)
        let at: Date
    }
    private static var committedCache: [String: CommittedEntry] = [:]
    private static let committedLock = NSLock()
    /// The pair of commits fixes the answer, except for a PR merged meanwhile
    /// without the base moving (not fetched yet): re-measure now and then anyway.
    private static let committedTTL: TimeInterval = 300

    /// `GitDiff.committedOutstandingLines`, re-measured only when HEAD or the
    /// base points somewhere new.
    static func committedOutstandingLines(
        worktreePath: String,
        recordedBase: String?,
        projectDefault: String? = nil,
        mergedPRs: MergedPRProvider
    ) -> (added: Int, removed: Int) {
        guard let baseRef = GitDiff.resolveBaseRef(
            worktreePath: worktreePath,
            recordedBase: recordedBase,
            projectDefault: projectDefault
        ),
              let shas = runGit(["rev-parse", "HEAD", baseRef], at: worktreePath)?
                .trimmingCharacters(in: .whitespacesAndNewlines), !shas.isEmpty else { return (0, 0) }
        // A merge the core has just seen changes the answer before HEAD or the
        // (unfetched) base moves: it is part of the key.
        let merged = WorktreePRStore.shared.mergedHead(worktreePath: worktreePath)?.headSHA ?? "-"
        let key = baseRef + " " + shas + " " + merged
        let now = Date()
        if let entry = committedLock.withLock({ committedCache[worktreePath] }),
           entry.key == key, now.timeIntervalSince(entry.at) < committedTTL {
            return entry.lines
        }
        let lines = GitDiff.committedOutstandingLines(
            worktreePath: worktreePath, baseRef: baseRef, mergedPRs: mergedPRs)
        committedLock.withLock { committedCache[worktreePath] = CommittedEntry(key: key, lines: lines, at: now) }
        return lines
    }

    static func evictCommitted(worktreePath: String) {
        committedLock.withLock { _ = committedCache.removeValue(forKey: worktreePath) }
    }

    /// Lines in files git does not track yet, counted the way `--numstat` would
    /// have if they were staged: newlines, plus one for a trailing partial line,
    /// and nothing at all for binary files. `--exclude-standard` keeps ignored
    /// build output from being mistaken for the agent's work.
    static func untrackedAddedLines(worktreePath: String) -> Int {
        guard let output = runGit(
            ["ls-files", "--others", "--exclude-standard", "-z"],
            at: worktreePath,
            timeout: listTimeout
        ) else { return 0 }

        let root = URL(fileURLWithPath: worktreePath)
        var total = 0
        var budget = maxUntrackedBytes
        for path in output.split(separator: "\0", omittingEmptySubsequences: true).prefix(maxUntrackedFiles) {
            guard budget > 0 else { break }
            guard let data = readForCounting(root.appendingPathComponent(String(path))) else { continue }
            budget -= data.count
            total += lineCount(of: data)
        }
        return total
    }

    /// Reads a whole untracked file, or nothing if it is empty or outsized.
    ///
    /// Deliberately a bounded `FileHandle` read and not a memory map: these are
    /// files an agent is actively writing, and a mapped file truncated out from
    /// under us faults the process rather than failing the read.
    private static func readForCounting(_ url: URL) -> Data? {
        guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
              size > 0, size <= maxUntrackedFileBytes,
              let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        return try? handle.read(upToCount: size)
    }

    /// Lines in one blob, with git's binary rule applied first.
    private static func lineCount(of data: Data) -> Int {
        guard !data.isEmpty else { return 0 }
        return data.withUnsafeBytes { raw -> Int in
            guard let base = raw.baseAddress else { return 0 }
            let newline = UInt8(ascii: "\n")
            // Binary files are the ones numstat prints "-" for; they contribute
            // no line counts, so neither should we.
            if memchr(base, Int32(0), min(raw.count, binarySniffWindow)) != nil { return 0 }

            var lines = 0
            var cursor = base
            var remaining = raw.count
            while remaining > 0, let hit = memchr(cursor, Int32(newline), remaining) {
                lines += 1
                let consumed = UnsafeRawPointer(hit) - cursor + 1
                cursor = UnsafeRawPointer(hit) + 1
                remaining -= consumed
            }
            // A last line with no terminator still counts as a line.
            if remaining > 0 { lines += 1 }
            return lines
        }
    }

    private static func runGit(
        _ arguments: [String],
        at path: String,
        timeout: TimeInterval = gitTimeout
    ) -> String? {
        GitProcess.run(arguments, in: path, timeout: timeout)
    }
}

/// Short-TTL cache so the dashboard shares one git-stats read across cards and
/// resolves off the main thread on a miss/stale. Mirrors WorktreeTitleCache.
final class WorktreeGitStatsCache {
    static let shared = WorktreeGitStatsCache()

    private struct Entry { let stats: WorktreeGitStats; let at: Date }
    private var entries: [String: Entry] = [:]
    private let lock = NSLock()
    private let ttl: TimeInterval = 8

    /// Cached stats if present, without any disk access. Nil if never resolved.
    func cachedStats(worktreePath: String) -> WorktreeGitStats? {
        lock.lock(); defer { lock.unlock() }
        return entries[worktreePath]?.stats
    }

    /// Drop the entry for a deleted worktree so churn doesn't grow the cache unbounded.
    func evict(worktreePath: String) {
        lock.lock(); defer { lock.unlock() }
        entries.removeValue(forKey: worktreePath)
        WorktreeGitStatsProvider.evictCommitted(worktreePath: worktreePath)
    }

    /// Serves a fresh cache entry without disk access, or resolves off-main on a
    /// miss/stale. `completion` runs on main with the resolved stats.
    func refresh(worktreePath: String, completion: @escaping (WorktreeGitStats) -> Void = { _ in }) {
        lock.lock()
        if let e = entries[worktreePath], Date().timeIntervalSince(e.at) < ttl {
            let cached = e.stats
            lock.unlock()
            DispatchQueue.main.async { completion(cached) }
            return
        }
        lock.unlock()
        DispatchQueue.global(qos: .userInitiated).async {
            let stats = WorktreeGitStatsProvider.stats(worktreePath: worktreePath)
            self.lock.lock(); self.entries[worktreePath] = Entry(stats: stats, at: Date()); self.lock.unlock()
            DispatchQueue.main.async { completion(stats) }
        }
    }
}
