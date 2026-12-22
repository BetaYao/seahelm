import XCTest
@testable import seahelm

final class GrokHooksSetupTests: XCTestCase {

    private func userEntry() -> [[String: Any]] {
        [["hooks": [["type": "command", "command": "/usr/local/bin/my-own-hook"]]]]
    }

    func testObservationHooksAreInstalledAsNativeGroups() throws {
        let (hooks, changed) = GrokHooksSetup.reconcile(existingHooks: [:])
        XCTAssertTrue(changed)
        for event in GrokHooksSetup.requiredEvents {
            XCTAssertNotNil(hooks[event], "\(event) should be installed")
        }
        XCTAssertNil(hooks["CwdChanged"])
        let groups = try XCTUnwrap(hooks["Stop"] as? [[String: Any]])
        let commands = groups.flatMap { ($0["hooks"] as? [[String: Any]]) ?? [] }
            .compactMap { $0["command"] as? String }
        XCTAssertEqual(commands.filter { $0.contains("seahelm-hook") && $0.hasSuffix(" grok") }.count, 1)
    }

    func testUserOwnedObservationHookKeepsOursAlongside() throws {
        let (hooks, changed) = GrokHooksSetup.reconcile(existingHooks: ["Stop": userEntry()])
        XCTAssertTrue(changed)
        let groups = try XCTUnwrap(hooks["Stop"] as? [[String: Any]])
        let commands = groups.flatMap { ($0["hooks"] as? [[String: Any]]) ?? [] }
            .compactMap { $0["command"] as? String }
        XCTAssertTrue(commands.contains("/usr/local/bin/my-own-hook"),
                      "user hook was disturbed: \(commands)")
        XCTAssertEqual(commands.filter { $0.contains("seahelm-hook") }.count, 1,
                       "ours must be present exactly once: \(commands)")
    }

    func testEnsureWritesTheFileAndSettles() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("seahelm.json")
        XCTAssertTrue(GrokHooksSetup.ensureHooksJSONForTests(at: url))
        XCTAssertTrue(GrokHooksSetup.ensureHooksJSONForTests(at: url), "already configured is success")
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        let hooks = try XCTUnwrap(root["hooks"] as? [String: Any])
        XCTAssertNotNil(hooks["SessionStart"])
        XCTAssertNotNil(hooks["Stop"])
    }
}
