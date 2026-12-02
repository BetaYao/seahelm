import XCTest
import AppKit
@testable import seahelm

/// The Browser column as laid out, read off real frames: shown and hidden,
/// squeezed by a narrow window, and the compact drawer.
final class ChromeBrowserColumnTests: XCTestCase {

    private var window: NSWindow!
    private var chrome: WindowChromeController!

    override func setUp() {
        super.setUp()
        chrome = WindowChromeController()
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1600, height: 800),
                          styleMask: [.titled, .resizable],
                          backing: .buffered, defer: false)
        window.contentViewController = chrome
        window.setContentSize(NSSize(width: 1600, height: 800))
        window.layoutIfNeeded()
    }

    override func tearDown() {
        window.contentViewController = nil
        window = nil
        chrome = nil
        super.tearDown()
    }

    private func find(_ id: String, in view: NSView? = nil) -> NSView? {
        let view = view ?? chrome.view
        if view.accessibilityIdentifier() == id { return view }
        for sub in view.subviews {
            if let hit = find(id, in: sub) { return hit }
        }
        return nil
    }

    private var browser: NSView { find("chrome.browserColumn")! }
    private var terminal: NSView { find("chrome.terminalColumn")! }
    private var toggle: NSView { find("chrome.icon.browser")! }

    private func apply(browserVisible: Bool, browserWidth: CGFloat = 520, collapsed: Bool = false) {
        chrome.applyState(
            ChromeLayoutState(width: 300, collapsed: collapsed, activePane: .firstMate,
                              browserVisible: browserVisible, browserWidth: browserWidth),
            animated: false)
        chrome.view.layoutSubtreeIfNeeded()
    }

    func testHiddenBrowserLeavesTerminalToTheEdge() {
        apply(browserVisible: false)
        XCTAssertTrue(browser.isHidden)
        XCTAssertEqual(terminal.frame.maxX, chrome.view.bounds.maxX, accuracy: 0.5)
        XCTAssertFalse(chrome.isBrowserShown)
    }

    func testShownBrowserIsTheThirdColumn() {
        apply(browserVisible: true)
        XCTAssertFalse(browser.isHidden)
        XCTAssertEqual(browser.frame.width, 520, accuracy: 0.5)
        XCTAssertEqual(browser.frame.maxX, chrome.view.bounds.maxX, accuracy: 0.5)
        XCTAssertEqual(terminal.frame.maxX, browser.frame.minX, accuracy: 0.5)
        XCTAssertEqual(terminal.frame.minX, 300, accuracy: 0.5)
        XCTAssertTrue(chrome.isBrowserShown)
    }

    func testToggleSitsInTheTopRightCornerEitherWay() {
        for visible in [false, true] {
            apply(browserVisible: visible)
            let frame = toggle.frame
            XCTAssertEqual(frame.maxX, chrome.view.bounds.maxX - ChromeLayoutMetrics.browserToggleInset,
                           accuracy: 0.5)
            // Flipped or not, it sits in the header row at the top.
            let top = chrome.view.isFlipped ? frame.minY : chrome.view.bounds.maxY - frame.maxY
            XCTAssertLessThan(top, ChromeLayoutMetrics.headerHeight)
            XCTAssertEqual(toggle.accessibilityValue() as? String, visible ? "shown" : "hidden")
        }
    }

    func testNarrowWindowSqueezesBrowserBeforeFleet() {
        window.setContentSize(NSSize(width: 1200, height: 800))
        apply(browserVisible: true)
        // 1200 - Fleet 300 - Terminal min 480 = 420.
        XCTAssertEqual(browser.frame.width, 420, accuracy: 0.5)
        XCTAssertEqual(terminal.frame.minX, 300, accuracy: 0.5)
    }

    func testCompactDrawerFloatsOverTheTerminal() {
        apply(browserVisible: true)
        chrome.setFloatsSidebarOverTerminal(true)
        chrome.view.layoutSubtreeIfNeeded()
        // Compact lays no column out, whatever the stored preference.
        XCTAssertTrue(browser.isHidden)
        XCTAssertFalse(chrome.isBrowserShown)

        chrome.setBrowserDrawerOpen(true)
        chrome.view.layoutSubtreeIfNeeded()
        XCTAssertFalse(browser.isHidden)
        XCTAssertTrue(chrome.isBrowserShown)
        XCTAssertEqual(terminal.frame.maxX, chrome.view.bounds.maxX, accuracy: 0.5)

        // Leaving compact closes the drawer; the column comes back.
        chrome.setFloatsSidebarOverTerminal(false)
        chrome.view.layoutSubtreeIfNeeded()
        XCTAssertFalse(chrome.browserDrawerOpen)
        XCTAssertEqual(terminal.frame.maxX, browser.frame.minX, accuracy: 0.5)
    }

    func testDrawerOnlyOpensInCompact() {
        apply(browserVisible: false)
        chrome.setBrowserDrawerOpen(true)
        XCTAssertFalse(chrome.browserDrawerOpen)
    }

    // MARK: Filling the window

    private var maximizeButton: NSView { find("chrome.icon.browserMaximize")! }

    func testMaximizeButtonOnlyWhileTheColumnIsLaidOut() {
        apply(browserVisible: false)
        XCTAssertTrue(maximizeButton.isHidden)
        apply(browserVisible: true)
        XCTAssertFalse(maximizeButton.isHidden)
        XCTAssertEqual(maximizeButton.frame.maxX, toggle.frame.minX - 2, accuracy: 0.5)
    }

    func testFilledBrowserTakesTerminalsRoomAndLeavesFleetAlone() {
        apply(browserVisible: true)
        let terminalWidth = terminal.frame.width
        chrome.setBrowserMaximized(true)
        chrome.view.layoutSubtreeIfNeeded()
        XCTAssertTrue(chrome.browserMaximized)
        XCTAssertTrue(terminal.isHidden)
        XCTAssertEqual(browser.frame.minX, 300, accuracy: 0.5, "Fleet keeps its width")
        XCTAssertEqual(browser.frame.maxX, chrome.view.bounds.maxX, accuracy: 0.5)
        XCTAssertEqual(terminal.frame.width, terminalWidth, accuracy: 0.5,
                       "Terminal is held at its width, so its grids never reflow")
        XCTAssertEqual(maximizeButton.accessibilityValue() as? String, "filled")

        // Fleet collapsed: the Browser fills the whole window.
        apply(browserVisible: true, collapsed: true)
        XCTAssertTrue(chrome.browserMaximized)
        XCTAssertEqual(browser.frame.minX, 0, accuracy: 0.5)

        chrome.setBrowserMaximized(false)
        apply(browserVisible: true)
        XCTAssertFalse(terminal.isHidden)
        XCTAssertEqual(terminal.frame.width, terminalWidth, accuracy: 0.5)
        XCTAssertEqual(browser.frame.width, 520, accuracy: 0.5, "the preferred width is untouched")
    }

    func testHidingTheBrowserOrGoingCompactEndsFilling() {
        apply(browserVisible: true)
        chrome.setBrowserMaximized(true)
        apply(browserVisible: false)
        XCTAssertFalse(chrome.browserMaximized)
        XCTAssertFalse(terminal.isHidden)

        apply(browserVisible: true)
        XCTAssertFalse(chrome.browserMaximized, "showing it again is the plain three columns")
        chrome.setBrowserMaximized(true)
        chrome.setFloatsSidebarOverTerminal(true)
        XCTAssertFalse(chrome.browserMaximized)
        chrome.setBrowserMaximized(true)
        XCTAssertFalse(chrome.browserMaximized, "compact offers no filling")
    }
}
