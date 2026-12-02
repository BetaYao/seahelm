import XCTest
@testable import seahelm

/// Covers the +/- badge on the dashboard card. The case that matters most is
/// the untracked one: an agent writes new files and leaves staging to the user,
/// so a card driven by `git diff HEAD` alone reports nothing for a worktree the
/// agent just filled with code.
final class WorktreeGitStatsTests: XCTestCase {

    private var tempDir: URL!

    override func tearDown() {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
        super.tearDown()
    }

    func testUntrackedFileCountsTowardAdded() throws {
        let repo = try makeRepo()
        try "a\nb\nc\nd\n".write(toFile: repo + "/tracked.txt", atomically: true, encoding: .utf8)
        try "p\nq\n".write(toFile: repo + "/staged-new.txt", atomically: true, encoding: .utf8)
        runGit(["add", "staged-new.txt"], in: repo)
        try "x\ny\nz\n".write(toFile: repo + "/brand-new.txt", atomically: true, encoding: .utf8)

        // 1 tracked edit + 2 staged + 3 untracked.
        XCTAssertEqual(WorktreeGitStatsProvider.stats(worktreePath: repo).added, 6)
    }

    func testLastLineWithoutNewlineStillCounts() throws {
        let repo = try makeRepo()
        try "one\ntwo".write(toFile: repo + "/partial.txt", atomically: true, encoding: .utf8)

        XCTAssertEqual(WorktreeGitStatsProvider.untrackedAddedLines(worktreePath: repo), 2)
    }

    /// numstat prints "-" for binary blobs rather than a count, so the untracked
    /// pass must not invent one either.
    func testUntrackedBinaryFileContributesNothing() throws {
        let repo = try makeRepo()
        var bytes = Data([0x00, 0x01, 0x02])
        bytes.append(contentsOf: [UInt8](repeating: UInt8(ascii: "\n"), count: 40))
        try bytes.write(to: URL(fileURLWithPath: repo + "/blob.bin"))

        XCTAssertEqual(WorktreeGitStatsProvider.untrackedAddedLines(worktreePath: repo), 0)
    }

    /// `--exclude-standard`: build output is not the agent's work.
    func testIgnoredFilesAreNotCounted() throws {
        let repo = try makeRepo()
        try "build/\n".write(toFile: repo + "/.gitignore", atomically: true, encoding: .utf8)
        runGit(["add", ".gitignore"], in: repo)
        runGit(["-c", "user.name=Test", "-c", "user.email=test@example.com",
                "commit", "-m", "ignore build"], in: repo)
        try FileManager.default.createDirectory(atPath: repo + "/build", withIntermediateDirectories: true)
        try "junk\njunk\njunk\n".write(toFile: repo + "/build/out.txt", atomically: true, encoding: .utf8)

        XCTAssertEqual(WorktreeGitStatsProvider.untrackedAddedLines(worktreePath: repo), 0)
    }

    func testEmptyUntrackedFileCountsNoLines() throws {
        let repo = try makeRepo()
        FileManager.default.createFile(atPath: repo + "/empty.txt", contents: Data())

        XCTAssertEqual(WorktreeGitStatsProvider.untrackedAddedLines(worktreePath: repo), 0)
    }

    func testCleanWorktreeReportsNothing() throws {
        let repo = try makeRepo()
        let stats = WorktreeGitStatsProvider.stats(worktreePath: repo)
        XCTAssertEqual(stats.added, 0)
        XCTAssertEqual(stats.removed, 0)
        // No upstream configured — ahead/behind stay unknown rather than zero.
        XCTAssertNil(stats.ahead)
        XCTAssertNil(stats.behind)
        XCTAssertTrue(stats.isEmpty)
    }

    // MARK: - committed work not yet in the base

    /// A clean worktree whose branch has commits main lacks still has work to
    /// put in a PR; the row used to read empty.
    func testCommittedBranchWorkCounts() throws {
        let repo = try makeRepo()
        let wt = try addWorktree(repo, branch: "feat/x", from: "main")
        try "1\n2\n3\n4\n".write(toFile: wt + "/new.txt", atomically: true, encoding: .utf8)
        try "a\nc\n".write(toFile: wt + "/tracked.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "work")

        let stats = WorktreeGitStatsProvider.stats(worktreePath: wt, recordedBase: "main")
        XCTAssertEqual(stats.added, 4)
        XCTAssertEqual(stats.removed, 1)
    }

    /// Committed and uncommitted work add up.
    func testCommittedAndUncommittedAddUp() throws {
        let repo = try makeRepo()
        let wt = try addWorktree(repo, branch: "feat/x", from: "main")
        try "1\n2\n".write(toFile: wt + "/committed.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "work")
        try "3\n4\n5\n".write(toFile: wt + "/draft.txt", atomically: true, encoding: .utf8)

        XCTAssertEqual(WorktreeGitStatsProvider.stats(worktreePath: wt, recordedBase: "main").added, 5)
    }

    /// Squash merged: main holds the same content without the branch's commit,
    /// so nothing is outstanding.
    func testSquashMergedWorkCountsNothing() throws {
        let repo = try makeRepo()
        let wt = try addWorktree(repo, branch: "feat/x", from: "main")
        try "1\n2\n".write(toFile: wt + "/new.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "work")
        try "1\n2\n".write(toFile: repo + "/new.txt", atomically: true, encoding: .utf8)
        commitAll(in: repo, message: "squash feat/x")

        XCTAssertTrue(WorktreeGitStatsProvider.stats(worktreePath: wt, recordedBase: "main").isEmpty)
    }

    /// A merged PR's head is the record of what went in: only later work counts.
    func testWorkAfterAMergedPRHeadOnlyCounts() throws {
        let repo = try makeRepo()
        let wt = try addWorktree(repo, branch: "feat/x", from: "main")
        try "1\n2\n".write(toFile: wt + "/merged.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "merged work")
        let head = gitOutput(["rev-parse", "HEAD"], in: wt)
        try "3\n".write(toFile: wt + "/later.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "later work")

        let stats = WorktreeGitStatsProvider.stats(
            worktreePath: wt, recordedBase: "main",
            mergedPRs: { _, _, _ in [MergedPRHead(number: 1, headSHA: head)] })
        XCTAssertEqual(stats.added, 1)
    }

    /// The root checkout has not pulled: local main is behind origin/main and
    /// the branch was cut from origin/main. Others' merged work is not its own.
    func testStaleLocalMainIsNotTheBase() throws {
        let repo = try makeRepo()
        let oldMain = gitOutput(["rev-parse", "main"], in: repo)
        try "x\ny\nz\n".write(toFile: repo + "/others.txt", atomically: true, encoding: .utf8)
        commitAll(in: repo, message: "someone else's merged PR")
        runGit(["update-ref", "refs/remotes/origin/main", "main"], in: repo)
        let wt = try addWorktree(repo, branch: "feat/x", from: "origin/main")
        try "1\n".write(toFile: wt + "/mine.txt", atomically: true, encoding: .utf8)
        commitAll(in: wt, message: "my work")
        runGit(["update-ref", "refs/heads/main", oldMain], in: repo)

        XCTAssertEqual(GitDiff.freshestTrunk("main", worktreePath: wt), "origin/main")
        XCTAssertEqual(WorktreeGitStatsProvider.stats(worktreePath: wt, recordedBase: "main").added, 1)
    }

    /// Local main strictly ahead of origin (unpushed trunk commits) is the base.
    func testLocalMainAheadOfOriginIsTheBase() throws {
        let repo = try makeRepo()
        runGit(["update-ref", "refs/remotes/origin/main", "main"], in: repo)
        try "x\n".write(toFile: repo + "/unpushed.txt", atomically: true, encoding: .utf8)
        commitAll(in: repo, message: "unpushed")

        XCTAssertEqual(GitDiff.freshestTrunk("main", worktreePath: repo), "main")
    }

    func testDivergedTrunkPrefersOrigin() throws {
        let repo = try makeRepo()
        runGit(["checkout", "-b", "other"], in: repo)
        try "o\n".write(toFile: repo + "/o.txt", atomically: true, encoding: .utf8)
        commitAll(in: repo, message: "origin side")
        runGit(["update-ref", "refs/remotes/origin/main", "other"], in: repo)
        runGit(["checkout", "main"], in: repo)
        try "l\n".write(toFile: repo + "/l.txt", atomically: true, encoding: .utf8)
        commitAll(in: repo, message: "local side")

        XCTAssertEqual(GitDiff.freshestTrunk("main", worktreePath: repo), "origin/main")
    }

    // MARK: - helpers

    private func addWorktree(_ repo: String, branch: String, from base: String) throws -> String {
        let path = tempDir.appendingPathComponent("wt-\(UUID().uuidString.prefix(8))").path
        runGit(["worktree", "add", path, "-b", branch, base], in: repo)
        return path
    }

    private func commitAll(in dir: String, message: String) {
        runGit(["add", "-A"], in: dir)
        runGit(["-c", "user.name=Test", "-c", "user.email=test@example.com",
                "commit", "-m", message], in: dir)
    }

    private func gitOutput(_ args: [String], in directory: String) -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        process.arguments = args
        process.currentDirectoryURL = URL(fileURLWithPath: directory)
        let out = Pipe()
        process.standardOutput = out
        process.standardError = Pipe()
        try? process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }

    private func makeRepo() throws -> String {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("seahelm-gitstats-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        let repo = tempDir.appendingPathComponent("repo").path
        runGit(["init", "-b", "main", repo], in: tempDir.path)
        try "a\nb\nc\n".write(toFile: repo + "/tracked.txt", atomically: true, encoding: .utf8)
        runGit(["add", "."], in: repo)
        runGit(["-c", "user.name=Test", "-c", "user.email=test@example.com",
                "commit", "-m", "init"], in: repo)
        return repo
    }

    private func runGit(_ args: [String], in directory: String) {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        process.arguments = args
        process.currentDirectoryURL = URL(fileURLWithPath: directory)
        let err = Pipe()
        process.standardOutput = Pipe()
        process.standardError = err
        try? process.run()
        let errData = err.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, String(data: errData, encoding: .utf8) ?? "")
    }
}
