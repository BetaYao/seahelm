import AppKit

/// A worktree's Browser start page: what it shows with no tab open, and what
/// a new tab ("+") shows — the same page either way. Quick actions first
/// (a new canvas, a web page), then an address field, then the items opened
/// here most recently, each a click away. It takes first responder, so ⌘W
/// with the keyboard here is the Browser's (and closes nothing else).
final class BrowserEmptyView: NSView, NSTextFieldDelegate {
    /// One recent item as the page lists it.
    struct Entry: Equatable {
        var key: String
        var title: String
        /// SF Symbol for what kind of item it is.
        var symbol: String
    }

    /// A recent item was clicked: its key.
    var onPick: ((String) -> Void)?
    /// Return in the address field: what was typed.
    var onSubmitAddress: ((String) -> Void)?
    /// "New Canvas".
    var onNewCanvas: (() -> Void)?

    /// Every row of the page is this wide, so their edges line up.
    static let columnWidth: CGFloat = 320

    private let actions = NSStackView()
    private let canvasTile = StartTile(symbol: "scribble.variable", title: "New Canvas")
    private let webTile = StartTile(symbol: "globe", title: "Open Web Page")
    private let recentHeading = NSTextField(labelWithString: "Recently opened")
    private let list = NSStackView()
    private var headingRow: NSStackView?
    let addressField = NSTextField()

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setAccessibilityIdentifier("browser.empty")

        canvasTile.target = self
        canvasTile.action = #selector(newCanvas)
        canvasTile.setAccessibilityIdentifier("browser.start.canvas")
        webTile.target = self
        webTile.action = #selector(openWeb)
        webTile.setAccessibilityIdentifier("browser.start.web")
        actions.setViews([canvasTile, webTile], in: .leading)
        actions.orientation = .horizontal
        actions.distribution = .fillEqually
        actions.spacing = 12
        actions.widthAnchor.constraint(equalToConstant: Self.columnWidth).isActive = true

        addressField.placeholderString = "Address or search"
        addressField.font = NSFont.systemFont(ofSize: 13)
        addressField.controlSize = .large
        addressField.bezelStyle = .roundedBezel
        addressField.delegate = self
        addressField.setAccessibilityIdentifier("browser.empty.address")
        addressField.widthAnchor.constraint(equalToConstant: Self.columnWidth).isActive = true

        recentHeading.font = NSFont.systemFont(ofSize: 11, weight: .semibold)
        recentHeading.textColor = Theme.textSecondary

        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 0
        list.setAccessibilityIdentifier("browser.recent")
        list.widthAnchor.constraint(equalToConstant: Self.columnWidth).isActive = true

        // Indented to the rows' symbols below it.
        let heading = NSStackView(views: [recentHeading])
        heading.edgeInsets = NSEdgeInsets(top: 0, left: 8, bottom: 0, right: 0)
        recentHeading.isHidden = false
        headingRow = heading

        let column = NSStackView(views: [actions, addressField, heading, list])
        column.orientation = .vertical
        column.alignment = .leading
        column.spacing = 6
        column.setCustomSpacing(16, after: actions)
        column.setCustomSpacing(28, after: addressField)
        column.translatesAutoresizingMaskIntoConstraints = false
        addSubview(column)
        NSLayoutConstraint.activate([
            column.centerXAnchor.constraint(equalTo: centerXAnchor),
            column.centerYAnchor.constraint(equalTo: centerYAnchor),
            column.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 16),
            column.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -16),
        ])
        setRecent([])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override var acceptsFirstResponder: Bool { true }

    /// The keyboard goes to the address field.
    func focus() {
        window?.makeFirstResponder(addressField)
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard selector == #selector(NSResponder.insertNewline(_:)) else { return false }
        let typed = addressField.stringValue
        guard !typed.trimmingCharacters(in: .whitespaces).isEmpty else { return true }
        addressField.stringValue = ""
        onSubmitAddress?(typed)
        return true
    }

    func setRecent(_ items: [Entry]) {
        list.arrangedSubviews.forEach { $0.removeFromSuperview() }
        headingRow?.isHidden = items.isEmpty
        list.isHidden = items.isEmpty
        for item in items {
            let button = RecentRow(title: item.title, symbol: item.symbol)
            button.target = self
            button.action = #selector(picked(_:))
            button.identifier = NSUserInterfaceItemIdentifier(item.key)
            button.toolTip = item.title
            button.setAccessibilityIdentifier("browser.recent.item")
            list.addArrangedSubview(button)
            button.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
        }
    }

    var recentTitlesForTesting: [String] {
        list.arrangedSubviews.compactMap { ($0 as? RecentRow)?.itemTitle }
    }
    func clickNewCanvasForTesting() { newCanvas() }

    @objc private func picked(_ sender: NSButton) {
        guard let key = sender.identifier?.rawValue else { return }
        onPick?(key)
    }

    @objc private func newCanvas() { onNewCanvas?() }

    /// A web page is typed into the address field.
    @objc private func openWeb() {
        focus()
    }
}

/// Something on the start page that lights up under the pointer.
private class HoverButton: NSButton {
    var hovering = false { didSet { needsDisplay = true } }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        isBordered = false
        title = ""
        wantsLayer = true
        translatesAutoresizingMaskIntoConstraints = false
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect],
                                       owner: self, userInfo: nil))
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override var wantsUpdateLayer: Bool { true }
    override func mouseEntered(with event: NSEvent) { hovering = true }
    override func mouseExited(with event: NSEvent) { hovering = false }
}

/// One of the start page's quick actions: a symbol over a title, the two
/// centred together on a soft rounded fill, brighter under the pointer.
private final class StartTile: HoverButton {
    private let icon = NSImageView()
    private let label = NSTextField(labelWithString: "")

    init(symbol: String, title: String) {
        super.init(frame: .zero)
        setAccessibilityLabel(title)
        layer?.cornerRadius = 10
        icon.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 22, weight: .regular))
        icon.contentTintColor = SemanticColors.accent
        label.stringValue = title
        label.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        label.textColor = NSColor.labelColor
        let stack = NSStackView(views: [icon, label])
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            heightAnchor.constraint(equalToConstant: 84),
        ])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override func updateLayer() {
        super.updateLayer()
        layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(hovering ? 0.11 : 0.05).cgColor
    }
}

/// A recently opened item: its kind's symbol, then its name, on a row the
/// width of the page, filled under the pointer.
private final class RecentRow: HoverButton {
    private let icon = NSImageView()
    private let label = NSTextField(labelWithString: "")

    init(title: String, symbol: String) {
        super.init(frame: .zero)
        setAccessibilityLabel(title)
        layer?.cornerRadius = 6
        icon.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 12, weight: .regular))
        icon.contentTintColor = Theme.textSecondary
        icon.translatesAutoresizingMaskIntoConstraints = false
        label.stringValue = title
        label.font = NSFont.systemFont(ofSize: 13)
        label.textColor = NSColor.labelColor
        label.lineBreakMode = .byTruncatingMiddle
        label.translatesAutoresizingMaskIntoConstraints = false
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addSubview(icon)
        addSubview(label)
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 26),
            icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
            icon.widthAnchor.constraint(equalToConstant: 16),
            icon.centerYAnchor.constraint(equalTo: centerYAnchor),
            label.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 8),
            label.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -8),
            label.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    /// The item's name, as the page lists it.
    var itemTitle: String { label.stringValue }

    override func updateLayer() {
        super.updateLayer()
        layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(hovering ? 0.08 : 0).cgColor
    }
}
