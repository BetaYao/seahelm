import XCTest
@testable import seahelm

final class ChromeLayoutStateTests: XCTestCase {
    func testToggleCollapseRemembersLastPane() {
        var s = ChromeLayoutState(width: 300, collapsed: false, activePane: .firstMate)
        s.setActivePane(.files)
        s.toggleCollapsed()
        XCTAssertTrue(s.isCollapsed)
        s.toggleCollapsed()
        XCTAssertFalse(s.isCollapsed)
        XCTAssertEqual(s.activePane, .files)
    }

    func testBrowserToggleLeavesFleetAlone() {
        var s = ChromeLayoutState(width: 300, collapsed: false, activePane: .files)
        XCTAssertFalse(s.browserVisible)
        s.toggleBrowser()
        XCTAssertTrue(s.browserVisible)
        XCTAssertFalse(s.isCollapsed)
        XCTAssertEqual(s.activePane, .files)
        s.toggleBrowser()
        XCTAssertFalse(s.browserVisible)
    }

    func testExpandFromCollapsedWithNoPaneDefaultsToFirstMate() {
        var s = ChromeLayoutState(width: 300, collapsed: true, activePane: nil)
        s.toggleCollapsed()
        XCTAssertFalse(s.isCollapsed)
        XCTAssertEqual(s.activePane, .firstMate)
    }

    func testSelectSamePaneWhenExpandedCollapses() {
        var s = ChromeLayoutState(width: 300, collapsed: false, activePane: .files)
        s.selectPane(.files) // re-click active → collapse (today's toggleSide)
        XCTAssertTrue(s.isCollapsed)
        XCTAssertEqual(s.activePane, .files)
    }

    func testSelectDifferentPaneExpandsAndSwitches() {
        var s = ChromeLayoutState(width: 300, collapsed: false, activePane: .files)
        s.selectPane(.schedules)
        XCTAssertFalse(s.isCollapsed)
        XCTAssertEqual(s.activePane, .schedules)
    }

    func testReselectingSchedulesReturnsToFleet() {
        var s = ChromeLayoutState(width: 300, collapsed: false, activePane: .schedules)
        s.selectPane(.schedules)
        XCTAssertFalse(s.isCollapsed)
        XCTAssertEqual(s.activePane, .firstMate)
    }
}
