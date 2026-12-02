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

    private let actions = NSStackView()
    private let canvasTile = StartTile(symbol: "scribble.variable", title: "New Canvas")
    private let webTile = StartTile(symbol: "globe", title: "Open Web Page")
    private let recentHeading = NSTextField(labelWithString: "Recently opened")
    private let list = NSStackView()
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
        actions.setViews([canvasTile, webTile], in: .center)
        actions.orientation = .horizontal
        actions.spacing = 12

        addressField.placeholderString = "Address or search"
        addressField.font = NSFont.systemFont(ofSize: 12)
        addressField.bezelStyle = .roundedBezel
        addressField.delegate = self
        addressField.setAccessibilityIdentifier("browser.empty.address")
        addressField.widthAnchor.constraint(equalToConstant: 280).isActive = true

        recentHeading.font = NSFont.systemFont(ofSize: 11, weight: .semibold)
        recentHeading.textColor = Theme.textSecondary

        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 2
        list.setAccessibilityIdentifier("browser.recent")
        list.widthAnchor.constraint(equalToConstant: 280).isActive = true

        let column = NSStackView(views: [actions, addressField, recentHeading, list])
        column.orientation = .vertical
        column.alignment = .centerX
        column.spacing = 10
        column.setCustomSpacing(20, after: actions)
        column.setCustomSpacing(22, after: addressField)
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
        recentHeading.isHidden = items.isEmpty
        list.isHidden = items.isEmpty
        for item in items {
            let button = NSButton(title: item.title, target: self, action: #selector(picked(_:)))
            button.bezelStyle = .recessed
            button.isBordered = false
            button.font = NSFont.systemFont(ofSize: 12)
            button.contentTintColor = SemanticColors.accent
            button.image = NSImage(systemSymbolName: item.symbol, accessibilityDescription: nil)?
                .withSymbolConfiguration(.init(pointSize: 11, weight: .regular))
            button.imagePosition = .imageLeading
            button.imageHugsTitle = true
            button.lineBreakMode = .byTruncatingMiddle
            button.identifier = NSUserInterfaceItemIdentifier(item.key)
            button.toolTip = item.title
            button.setAccessibilityIdentifier("browser.recent.item")
            list.addArrangedSubview(button)
        }
    }

    var recentTitlesForTesting: [String] {
        list.arrangedSubviews.compactMap { ($0 as? NSButton)?.title }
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

/// One of the start page's quick actions: a symbol over a title on a soft
/// rounded fill, brighter under the pointer.
private final class StartTile: NSButton {
    private var hovering = false { didSet { needsDisplay = true } }

    init(symbol: String, title: String) {
        super.init(frame: .zero)
        self.title = title
        image = NSImage(systemSymbolName: symbol, accessibilityDescription: title)?
            .withSymbolConfiguration(.init(pointSize: 20, weight: .regular))
        imagePosition = .imageAbove
        isBordered = false
        bezelStyle = .regularSquare
        font = NSFont.systemFont(ofSize: 12)
        wantsLayer = true
        layer?.cornerRadius = 10
        translatesAutoresizingMaskIntoConstraints = false
        widthAnchor.constraint(equalToConstant: 128).isActive = true
        heightAnchor.constraint(equalToConstant: 76).isActive = true
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect],
                                       owner: self, userInfo: nil))
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override var wantsUpdateLayer: Bool { true }

    override func updateLayer() {
        super.updateLayer()
        let fg = NSColor.labelColor
        layer?.backgroundColor = fg.withAlphaComponent(hovering ? 0.12 : 0.06).cgColor
        contentTintColor = SemanticColors.accent
    }

    override func mouseEntered(with event: NSEvent) { hovering = true }
    override func mouseExited(with event: NSEvent) { hovering = false }
}
