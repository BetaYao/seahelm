import CoreGraphics

/// Where the room for the Browser column comes from. Pure, so the order —
/// grow the window, then squeeze Terminal to its minimum, then squeeze
/// Browser — is unit-tested rather than read off live frames. Fleet is never
/// taken from: its width is an input, never an output.
enum BrowserFit {

    /// Width the window should take on to show Browser at `browserWidth`:
    /// unchanged when it already fits, else grown toward the room the screen
    /// allows, never shrunk.
    static func windowWidth(current: CGFloat, maxWidth: CGFloat,
                            fleetWidth: CGFloat, browserWidth: CGFloat) -> CGFloat {
        let need = fleetWidth + ChromeLayoutMetrics.minTerminalWidth
            + max(browserWidth, ChromeLayoutMetrics.minBrowserWidth)
        guard current < need else { return current }
        return max(current, min(need, maxWidth))
    }

    /// The Browser column's laid-out width in a window `windowWidth` wide:
    /// the preferred width while Terminal keeps its minimum, else what is left
    /// over, but never below Browser's own minimum (Terminal goes under its
    /// minimum first — the window is too narrow for both).
    static func columnWidth(preferred: CGFloat, windowWidth: CGFloat,
                            fleetWidth: CGFloat) -> CGFloat {
        let preferred = max(preferred, ChromeLayoutMetrics.minBrowserWidth)
        let room = windowWidth - fleetWidth - ChromeLayoutMetrics.minTerminalWidth
        return max(ChromeLayoutMetrics.minBrowserWidth, min(preferred, room))
    }

    /// A drag on the Terminal | Browser divider: the new preferred width,
    /// within Browser's minimum and what leaves Terminal its minimum.
    static func draggedWidth(_ width: CGFloat, windowWidth: CGFloat,
                             fleetWidth: CGFloat) -> CGFloat {
        let room = windowWidth - fleetWidth - ChromeLayoutMetrics.minTerminalWidth
        return max(ChromeLayoutMetrics.minBrowserWidth, min(width, room))
    }

    /// The compact drawer: the preferred width, but never more than 85% of
    /// the window, so a strip of terminal stays visible to click away.
    static func drawerWidth(preferred: CGFloat, windowWidth: CGFloat) -> CGFloat {
        min(max(preferred, ChromeLayoutMetrics.minBrowserWidth), windowWidth * 0.85)
    }
}
