import XCTest
@testable import seahelm

/// seahelm-core's `git.*` / `fs.*` answers, as the core writes them
/// (`seahelmd/crates/core/src/git_rpc.rs`), read into the app's types.
final class CoreGitTests: XCTestCase {

    func testReadsBranchChangesSinceAMergedPR() throws {
        let reply: [String: Any] = [
            "basis": ["kind": "since_merged_pr", "base_ref": "origin/main",
                      "pr": ["number": 42, "head_sha": "abc123"]],
            "files": [
                ["path": "draft.txt", "status": "A", "stage": "untracked"],
                ["path": "new.rs", "old_path": "old.rs", "status": "R", "stage": "committed"],
            ],
            "total_count": 7,
            "conflicted_paths": ["new.rs"],
            "diff_anchor": "abc123",
            "fetched_at": 1_700_000_000.5,
        ]
        let b = try XCTUnwrap(CoreGit.decodeBranchChanges(reply))
        XCTAssertEqual(b.basis, .sinceMergedPR(MergedPRHead(number: 42, headSHA: "abc123"), baseRef: "origin/main"))
        XCTAssertEqual(b.files.map(\.path), ["draft.txt", "new.rs"])
        XCTAssertEqual(b.files[1].oldPath, "old.rs")
        XCTAssertEqual(b.files[1].status, .renamed)
        XCTAssertEqual(b.files[1].stage, .committed)
        XCTAssertEqual(b.totalCount, 7)
        XCTAssertTrue(b.isTruncated)
        XCTAssertEqual(b.conflictedPaths, ["new.rs"])
        XCTAssertEqual(b.diffAnchor, "abc123")
        XCTAssertEqual(b.fetchedAt, Date(timeIntervalSince1970: 1_700_000_000.5))
    }

    func testReadsTheOtherBases() {
        XCTAssertEqual(CoreGit.decodeBasis(["kind": "merge_result", "base_ref": "main"]), .mergeResult(baseRef: "main"))
        XCTAssertEqual(CoreGit.decodeBasis(["kind": "working_tree"]), .workingTree)
        XCTAssertNil(CoreGit.decodeBasis(["kind": "something_new"]), "an answer it cannot read falls back to the disk")
        XCTAssertNil(CoreGit.decodeBranchChanges(["files": []]))
    }

    func testReadsASnapshotIntoParsedDiffs() throws {
        let reply: [String: Any] = [
            "files": [["path": "a.txt", "status": "M", "stage": "unstaged"],
                      ["path": "n.txt", "status": "A", "stage": "untracked"]],
            "total_count": 2,
            "parts": [
                ["stage": "unstaged", "text": "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n"],
                ["stage": "untracked", "text": "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,1 @@\n+hi\n"],
            ],
        ]
        let s = try XCTUnwrap(CoreGit.decodeSnapshot(reply))
        XCTAssertEqual(s.changedFiles.map(\.path), ["a.txt", "n.txt"])
        XCTAssertEqual(s.files.map(\.path), ["a.txt", "n.txt"])
        XCTAssertEqual(s.files[0].additions, 1)
        XCTAssertEqual(s.files[0].deletions, 1)
        XCTAssertEqual(s.files[1].status, .added)
        XCTAssertEqual(s.files[1].stage, .untracked)
        XCTAssertEqual(s.totalChangedFileCount, 2)
    }

    func testReadsStatsEntriesAndReads() {
        XCTAssertEqual(CoreGit.decodeStats(["added": 3, "removed": 1, "ahead": 2, "behind": NSNull()]),
                       WorktreeGitStats(added: 3, removed: 1, ahead: 2, behind: nil))
        XCTAssertEqual(CoreGit.decodeEntries(["entries": [["path": "src", "dir": true], ["path": "src/a.rs", "dir": false]]]),
                       [WorktreePathEntry(relativePath: "src", isDirectory: true),
                        WorktreePathEntry(relativePath: "src/a.rs", isDirectory: false)])
        XCTAssertEqual(CoreGit.decodeRead(["kind": "text", "text": "hi", "size": 2]), .text("hi"))
        XCTAssertEqual(CoreGit.decodeRead(["kind": "too_large", "size": 9]), .unreadable)
        XCTAssertNil(CoreGit.decodeRead([:]))
    }

    /// Under XCTest the core's socket is a path that does not exist, so every
    /// caller reads the disk itself, as before.
    func testNoCoreMeansNoAnswer() {
        XCTAssertNil(CoreGit.stats(worktreePath: "/tmp"))
        XCTAssertNil(CoreGit.read(path: "/tmp/x", maxBytes: 10))
    }

    func testDecodesADirectoryListing() {
        let r: [String: Any] = ["entries": [["name": "src", "dir": true], ["name": "a.txt", "dir": false], ["name": ""]]]
        XCTAssertEqual(CoreGit.decodeDir(r), [
            CoreGit.DirEntry(name: "src", isDirectory: true),
            CoreGit.DirEntry(name: "a.txt", isDirectory: false),
        ])
        XCTAssertNil(CoreGit.decodeDir([:]))
    }

    /// A refusal is shown and not retried here; a core that cannot answer
    /// leaves the write to the app.
    func testWriteOutcomes() {
        XCTAssertEqual(CoreGit.writeOutcome(.success(["path": "/w/a copy.txt"])), .done("/w/a copy.txt"))
        XCTAssertEqual(CoreGit.writeOutcome(.success(["ok": true])), .done(nil))
        XCTAssertEqual(
            CoreGit.writeOutcome(.failure(.rpc(code: -32060, message: "“a” already exists."))),
            .refused("“a” already exists."))
        XCTAssertEqual(
            CoreGit.writeOutcome(.failure(.rpc(code: -32602, message: "not inside a worktree seahelm knows"))),
            .unavailable)
        XCTAssertEqual(CoreGit.writeOutcome(.failure(.unreachable)), .unavailable)
    }
}
