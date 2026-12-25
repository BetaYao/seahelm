import XCTest
@testable import seahelm

final class AntigravityTrustTests: XCTestCase {
    func testTrustInAddsWorkspaceAndPreservesOtherKeys() throws {
        let tmp = FileManager.default.temporaryDirectory
            .appendingPathComponent("seahelm-agy-trust-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }

        let wt = tmp.appendingPathComponent("repo-worktrees/task-1")
        try FileManager.default.createDirectory(at: wt, withIntermediateDirectories: true)
        let file = tmp.appendingPathComponent("settings.json")
        try #"{"model":"Gemini Neon (High)","trustedWorkspaces":["/existing"]}"#
            .write(to: file, atomically: true, encoding: .utf8)

        try AntigravityTrust.trustIn(file: file, dirPath: wt.path)
        let first = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        XCTAssertEqual(first?["model"] as? String, "Gemini Neon (High)")
        let list = first?["trustedWorkspaces"] as? [String]
        XCTAssertEqual(list, ["/existing", AntigravityTrust.normalizedStoragePath(wt.path)])

        // Idempotent: second call does not duplicate the entry.
        try AntigravityTrust.trustIn(file: file, dirPath: wt.path)
        let second = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        XCTAssertEqual((second?["trustedWorkspaces"] as? [String])?.count, 2)
    }

    func testInheritTrustOnlyPropagatesFromTrustedRepo() throws {
        let tmp = FileManager.default.temporaryDirectory
            .appendingPathComponent("seahelm-agy-inherit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }

        let repo = tmp.appendingPathComponent("saas-mono")
        let other = tmp.appendingPathComponent("other-repo")
        let wt = tmp.appendingPathComponent("saas-mono-worktrees/task-1")
        let wtOther = tmp.appendingPathComponent("other-repo-worktrees/task-2")
        for d in [repo, other, wt, wtOther] {
            try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        }

        let file = tmp.appendingPathComponent("settings.json")
        let initial = try JSONSerialization.data(
            withJSONObject: ["trustedWorkspaces": [AntigravityTrust.normalizedStoragePath(repo.path)]]
        )
        try initial.write(to: file)

        try AntigravityTrust.inheritTrustIn(file: file, from: other.path, to: wtOther.path)
        let afterOther = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        XCTAssertEqual((afterOther?["trustedWorkspaces"] as? [String])?.count, 1)

        try AntigravityTrust.inheritTrustIn(file: file, from: repo.path, to: wt.path)
        let afterRepo = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        XCTAssertEqual(
            afterRepo?["trustedWorkspaces"] as? [String],
            [AntigravityTrust.normalizedStoragePath(repo.path), AntigravityTrust.normalizedStoragePath(wt.path)]
        )
    }
}
