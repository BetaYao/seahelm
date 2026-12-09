import Foundation
import CoreGraphics

/// What the left column shows. `firstMate` is the fleet list. A config
/// still holding the retired `changes` decodes to nil, i.e. the fleet.
enum ChromeLeftPane: String, Equatable, Codable {
    case firstMate, files, schedules
}

struct ChromeLayoutState: Equatable {
    var width: CGFloat
    private(set) var isCollapsed: Bool
    private(set) var activePane: ChromeLeftPane?
    /// The Browser column (third column) is shown: the selected worktree's
    /// setting (`BrowserTabStore.isVisible`), adopted on every selection
    /// change. In compact it is kept but not laid out; the drawer stands in.
    var browserVisible: Bool
    /// The Browser column's preferred width; the laid-out width may be less
    /// when the window cannot fit it (`BrowserFit.columnWidth`).
    var browserWidth: CGFloat

    init(width: CGFloat, collapsed: Bool, activePane: ChromeLeftPane?,
         browserVisible: Bool = false,
         browserWidth: CGFloat = ChromeLayoutMetrics.defaultBrowserWidth) {
        self.width = width
        self.isCollapsed = collapsed
        self.activePane = activePane
        self.browserVisible = browserVisible
        self.browserWidth = browserWidth
    }

    mutating func toggleBrowser() {
        browserVisible.toggle()
    }

    /// Icon click: same pane while expanded → collapse; otherwise select + expand.
    /// Schedules is a detour from the fleet, not a place to collapse from:
    /// clicking it again goes back to the fleet.
    mutating func selectPane(_ pane: ChromeLeftPane) {
        if !isCollapsed, activePane == pane {
            if pane == .schedules {
                activePane = .firstMate
            } else {
                isCollapsed = true
            }
            return
        }
        activePane = pane
        isCollapsed = false
    }

    mutating func setActivePane(_ pane: ChromeLeftPane) {
        activePane = pane
        isCollapsed = false
    }

    mutating func toggleCollapsed() {
        setCollapsed(!isCollapsed)
    }

    mutating func setCollapsed(_ collapsed: Bool) {
        if collapsed {
            isCollapsed = true
        } else {
            isCollapsed = false
            if activePane == nil { activePane = .firstMate }
        }
    }
}
