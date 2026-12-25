import XCTest
@testable import seahelm

final class PreviewFragmentTests: XCTestCase {
    func testAHiddenFragmentRootIsShown() {
        let fragment = #"<section id="flowchart" class="panel" hidden><h1>Flow</h1></section>"#
        XCTAssertTrue(PreviewWebView.isFragment(fragment))
        let page = PreviewWebView.previewable(fragment)
        XCTAssertTrue(page.hasPrefix(fragment))
        XCTAssertTrue(page.contains("removeAttribute('hidden')"))
    }

    func testAWholeDocumentIsLeftAsWritten() {
        for doc in ["<!DOCTYPE html><p hidden>x</p>",
                    "<html><body><section hidden></section></body></html>",
                    "<BODY><div hidden></div></BODY>"] {
            XCTAssertFalse(PreviewWebView.isFragment(doc), doc)
            XCTAssertEqual(PreviewWebView.previewable(doc), doc)
        }
    }
}
