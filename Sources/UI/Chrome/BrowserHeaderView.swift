import AppKit

/// The Browser column's header row: the same height and immersive colour as
/// the terminal header beside it, so the three columns read as one title bar.
/// Its trailing end stays clear for the window's Browser toggle, which the
/// chrome places over the corner. It carries the selected worktree's Browser
/// tabs; with none open it shows the column's name instead.
final class BrowserHeaderView: NSView {
    private let titleLabel = NSTextField(labelWithString: "Browser")
    /// The tabs of the worktree on screen. The dashboard fills it
    /// (`apply(items:selectedId:)`) and handles its taps.
    let tabStrip = EditTabStripView()
    /// "+": a blank web tab in the worktree on screen.
    var onNewTab: (() -> Void)?
    private let newTabButton = NSButton()
    private var titleLeading: NSLayoutConstraint!
    private var tabsLeading: NSLayoutConstraint!
    private var colorSchemeObserver: NSObjectProtocol?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setup()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        setup()
    }

    deinit {
        if let colorSchemeObserver {
            NotificationCenter.default.removeObserver(colorSchemeObserver)
        }
    }

    override var mouseDownCanMoveWindow: Bool { true }

    private func setup() {
        wantsLayer = true
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityIdentifier("chrome.browserHeader")

        titleLabel.font = NSFont.systemFont(ofSize: 12, weight: .semibold)
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.translatesAutoresizingMaskIntoConstraints = false
        titleLabel.setAccessibilityIdentifier("chrome.browserTitle")
        addSubview(titleLabel)

        tabStrip.translatesAutoresizingMaskIntoConstraints = false
        tabStrip.isHidden = true
        tabStrip.setAccessibilityIdentifier("browser.tabs")
        addSubview(tabStrip)

        newTabButton.image = NSImage(systemSymbolName: "plus", accessibilityDescription: "New Tab")
        newTabButton.imagePosition = .imageOnly
        newTabButton.isBordered = false
        newTabButton.bezelStyle = .regularSquare
        newTabButton.target = self
        newTabButton.action = #selector(newTabClicked)
        newTabButton.toolTip = "New Tab"
        newTabButton.translatesAutoresizingMaskIntoConstraints = false
        newTabButton.setAccessibilityIdentifier("browser.newTab")
        addSubview(newTabButton)

        // The toggle and, left of it, the maximize button.
        let trailingClear = ChromeLayoutMetrics.browserToggleSize * 2 + 2
            + ChromeLayoutMetrics.browserToggleInset * 2
        titleLeading = titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12)
        tabsLeading = tabStrip.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 6)
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: ChromeLayoutMetrics.headerHeight),
            titleLeading,
            titleLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            titleLabel.trailingAnchor.constraint(lessThanOrEqualTo: newTabButton.leadingAnchor, constant: -6),
            newTabButton.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -trailingClear),
            newTabButton.centerYAnchor.constraint(equalTo: centerYAnchor),
            newTabButton.widthAnchor.constraint(equalToConstant: 22),
            newTabButton.heightAnchor.constraint(equalToConstant: 22),
            tabsLeading,
            tabStrip.centerYAnchor.constraint(equalTo: centerYAnchor),
            tabStrip.trailingAnchor.constraint(equalTo: newTabButton.leadingAnchor, constant: -4),
        ])

        colorSchemeObserver = NotificationCenter.default.addObserver(
            forName: .ghosttyColorSchemeDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            self?.refreshImmersion()
        }
        refreshImmersion()
    }

    /// Room kept at the leading end (the traffic lights, while the Browser
    /// fills the window with no fleet beside it).
    func setLeadingInset(_ inset: CGFloat) {
        titleLeading.constant = 12 + inset
        tabsLeading.constant = 6 + inset
    }

    func apply(items: [EditTabStripView.Item], selectedId: String?) {
        tabStrip.apply(items: items, selectedId: selectedId)
        tabStrip.isHidden = items.isEmpty
        titleLabel.isHidden = !items.isEmpty
    }

    func refreshImmersion() {
        let bridge = GhosttyBridge.shared
        layer?.backgroundColor = bridge.terminalChromeBackground.cgColor
        titleLabel.textColor = bridge.terminalChromeForeground.withAlphaComponent(0.7)
        newTabButton.contentTintColor = bridge.terminalChromeForeground.withAlphaComponent(0.7)
    }

    @objc private func newTabClicked() { onNewTab?() }

    func clickNewTabForTesting() { newTabClicked() }
}
