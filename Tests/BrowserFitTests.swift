import XCTest
@testable import seahelm

/// Fleet 300 + Terminal min 480 + Browser 520 = 1300 throughout.
final class BrowserFitTests: XCTestCase {

    func testWideWindowIsLeftAlone() {
        XCTAssertEqual(BrowserFit.windowWidth(current: 1600, maxWidth: 2000,
                                              fleetWidth: 300, browserWidth: 520), 1600)
    }

    func testNarrowWindowGrowsToFit() {
        XCTAssertEqual(BrowserFit.windowWidth(current: 1100, maxWidth: 2000,
                                              fleetWidth: 300, browserWidth: 520), 1300)
    }

    func testGrowthStopsAtTheScreen() {
        XCTAssertEqual(BrowserFit.windowWidth(current: 1100, maxWidth: 1200,
                                              fleetWidth: 300, browserWidth: 520), 1200)
    }

    func testWindowWiderThanTheScreenIsNeverShrunk() {
        XCTAssertEqual(BrowserFit.windowWidth(current: 1250, maxWidth: 1200,
                                              fleetWidth: 300, browserWidth: 520), 1250)
    }

    func testColumnKeepsPreferredWidthWhenItFits() {
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 520, windowWidth: 1600, fleetWidth: 300), 520)
    }

    func testTerminalGivesWayFirstThenBrowser() {
        // 1200 - 300 - 480 = 420: Terminal at its minimum, Browser takes the rest.
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 520, windowWidth: 1200, fleetWidth: 300), 420)
        // Less than Browser's minimum left: Browser stops at 360, Terminal goes under.
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 520, windowWidth: 1000, fleetWidth: 300), 360)
    }

    func testFleetIsNeverTakenFrom() {
        // A collapsed fleet frees its width for Browser; a shown one keeps all of it.
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 700, windowWidth: 1200, fleetWidth: 0), 700)
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 700, windowWidth: 1200, fleetWidth: 300), 420)
    }

    func testPreferredBelowMinimumIsRaised() {
        XCTAssertEqual(BrowserFit.columnWidth(preferred: 100, windowWidth: 1600, fleetWidth: 300), 360)
    }

    func testDragStaysBetweenMinimums() {
        XCTAssertEqual(BrowserFit.draggedWidth(200, windowWidth: 1600, fleetWidth: 300), 360)
        XCTAssertEqual(BrowserFit.draggedWidth(1000, windowWidth: 1600, fleetWidth: 300), 820)
        XCTAssertEqual(BrowserFit.draggedWidth(600, windowWidth: 1600, fleetWidth: 300), 600)
    }

    func testDrawerLeavesTerminalToClickAway() {
        XCTAssertEqual(BrowserFit.drawerWidth(preferred: 520, windowWidth: 700), 520)
        XCTAssertEqual(BrowserFit.drawerWidth(preferred: 520, windowWidth: 500), 425)
    }
}
