import Foundation
import CoreGraphics

enum ChromeLeftPane: String, Equatable, Codable {
    case firstMate, files, changes
}

/// Legacy left-column pane tags used by dashboard keymap shortcuts (files / changes).
enum LeftPane: Int, CaseIterable {
    case file = 1
    case change = 2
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
    mutating func selectPane(_ pane: ChromeLeftPane) {
        if !isCollapsed, activePane == pane {
            isCollapsed = true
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
