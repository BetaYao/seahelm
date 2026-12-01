import XCTest
@testable import seahelm

/// What a line typed into the Browser's address bar opens.
final class BrowserAddressTests: XCTestCase {

    private func open(_ typed: String) -> String? { BrowserAddress.url(from: typed)?.absoluteString }

    func testAURLWithASchemeIsTakenAsWritten() {
        XCTAssertEqual(open("https://example.com/a?b=c"), "https://example.com/a?b=c")
        XCTAssertEqual(open("  http://localhost:3000  "), "http://localhost:3000")
    }

    func testLocalAddressesGoOverHTTP() {
        XCTAssertEqual(open("localhost:3000"), "http://localhost:3000")
        XCTAssertEqual(open("127.0.0.1:8080/api"), "http://127.0.0.1:8080/api")
        XCTAssertEqual(open("192.168.1.4"), "http://192.168.1.4")
        XCTAssertEqual(open("mac.local:5000"), "http://mac.local:5000")
    }

    func testHostsGoOverHTTPS() {
        XCTAssertEqual(open("example.com"), "https://example.com")
        XCTAssertEqual(open("docs.seahelm.dev/x"), "https://docs.seahelm.dev/x")
    }

    func testAnythingElseIsASearch() {
        let url = BrowserAddress.url(from: "swift concurrency")
        XCTAssertEqual(url?.host, "www.google.com")
        XCTAssertEqual(URLComponents(url: url!, resolvingAgainstBaseURL: false)?
            .queryItems?.first?.value, "swift concurrency")
        XCTAssertEqual(BrowserAddress.url(from: "readme.md")?.host, "readme.md",
                       "a dotted word with a letter suffix reads as a host")
        XCTAssertEqual(BrowserAddress.url(from: "v1.2")?.host, "www.google.com")
    }

    func testNothingTypedOpensNothing() {
        XCTAssertNil(BrowserAddress.url(from: "   "))
    }
}
