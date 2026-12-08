import XCTest
@testable import seahelm

final class AntigravityHooksSetupTests: XCTestCase {
    private let command = "/Users/x/.local/bin/seahelm-hook antigravity"

    func testWritesOneNamedEntryAndSettles() throws {
        let url = try makeTempDir().appendingPathComponent("config/hooks.json")
        XCTAssertTrue(AntigravityHooksSetup.ensureHooksJSONForTests(at: url, command: command))
        let entry = try XCTUnwrap(read(url)["seahelm"] as? [String: Any])
        for event in ["SessionStart", "PreInvocation", "Stop"] {
            let list = try XCTUnwrap(entry[event] as? [[String: Any]], "missing \(event)")
            XCTAssertEqual(list.first?["command"] as? String, command)
            XCTAssertEqual(list.first?["type"] as? String, "command")
        }
        let tool = try XCTUnwrap(entry["PostToolUse"] as? [[String: Any]])
        XCTAssertEqual(tool.first?["matcher"] as? String, "*")
        let hooks = try XCTUnwrap(tool.first?["hooks"] as? [[String: Any]])
        XCTAssertEqual(hooks.first?["command"] as? String, command)
        // Its stdout would be read as a permission decision.
        XCTAssertNil(entry["PreToolUse"])

        let before = try Data(contentsOf: url)
        XCTAssertTrue(AntigravityHooksSetup.ensureHooksJSONForTests(at: url, command: command))
        XCTAssertEqual(try Data(contentsOf: url), before)
    }

    func testKeepsTheUsersHooksAndFixesOurs() throws {
        let url = try makeTempDir().appendingPathComponent("hooks.json")
        let audit: [String: Any] = [
            "PreToolUse": [["matcher": "run_command", "hooks": [["command": "./audit.sh"]]]],
        ]
        try JSONSerialization.data(withJSONObject: [
            "audit": audit,
            "seahelm": ["Stop": [["command": "/old/seahelm-hook antigravity"]]],
        ]).write(to: url)
        XCTAssertTrue(AntigravityHooksSetup.ensureHooksJSONForTests(at: url, command: command))
        let root = try read(url)
        XCTAssertTrue(NSDictionary(dictionary: try XCTUnwrap(root["audit"] as? [String: Any])).isEqual(to: audit))
        let ours = try XCTUnwrap(root["seahelm"] as? [String: Any])
        XCTAssertTrue(NSDictionary(dictionary: ours)
            .isEqual(to: AntigravityHooksSetup.requiredEntry(command: command)))
    }

    func testLeavesAFileItCannotReadAlone() throws {
        let url = try makeTempDir().appendingPathComponent("hooks.json")
        try "[1, 2]".write(to: url, atomically: true, encoding: .utf8)
        XCTAssertFalse(AntigravityHooksSetup.ensureHooksJSONForTests(at: url, command: command))
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "[1, 2]")
    }

    /// The retired wizard wrote every agent it knew; that still means every
    /// agent, Antigravity included. A real pick stays a pick.
    func testTheWizardsWholeListInstallsAgentsAddedSince() {
        XCTAssertTrue(AgentHookInstaller.installsEverything([]))
        XCTAssertTrue(AgentHookInstaller.installsEverything(["claude", "codex", "cursor", "opencode", "pi"]))
        XCTAssertFalse(AgentHookInstaller.installsEverything(["claude", "codex"]))
    }

    private func read(_ url: URL) throws -> [String: Any] {
        try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    private func makeTempDir() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
}
