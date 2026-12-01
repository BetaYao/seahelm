import AppKit

/// What a worktree's Browser shows with no tab open — "Nothing open", an
/// address field to open a web page, and the items opened here most
/// recently, each a click away — and, without the field, what a blank web
/// tab shows under its own address bar. It takes first responder, so ⌘W with
/// the keyboard here is the Browser's (and closes nothing else).
final class BrowserEmptyView: NSView, NSTextFieldDelegate {
    /// A recent item was clicked: its key.
    var onPick: ((String) -> Void)?
    /// Return in the address field: what was typed.
    var onSubmitAddress: ((String) -> Void)?

    private let label: NSTextField
    private let recentHeading = NSTextField(labelWithString: "Recently opened")
    private let list = NSStackView()
    /// Only on the no-tab page.
    let addressField: NSTextField?

    init(title: String? = "Nothing open", showsAddress: Bool = true) {
        label = NSTextField(labelWithString: title ?? "")
        label.isHidden = title == nil
        addressField = showsAddress ? NSTextField() : nil
        super.init(frame: .zero)
        setAccessibilityIdentifier(showsAddress ? "browser.empty" : "browser.blank")

        label.font = NSFont.systemFont(ofSize: 12)
        label.textColor = Theme.textSecondary
        label.alignment = .center

        recentHeading.font = NSFont.systemFont(ofSize: 11, weight: .semibold)
        recentHeading.textColor = Theme.textSecondary

        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 2
        list.setAccessibilityIdentifier("browser.recent")

        var views: [NSView] = [label]
        if let addressField {
            addressField.placeholderString = "Address or search"
            addressField.font = NSFont.systemFont(ofSize: 12)
            addressField.bezelStyle = .roundedBezel
            addressField.delegate = self
            addressField.setAccessibilityIdentifier("browser.empty.address")
            addressField.widthAnchor.constraint(equalToConstant: 280).isActive = true
            views.append(addressField)
        }
        views += [recentHeading, list]
        let column = NSStackView(views: views)
        column.orientation = .vertical
        column.alignment = .centerX
        column.spacing = 10
        column.setCustomSpacing(18, after: label)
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

    /// The address field when there is one, else this view.
    func focus() {
        window?.makeFirstResponder(addressField ?? self)
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard selector == #selector(NSResponder.insertNewline(_:)), let field = addressField else { return false }
        let typed = field.stringValue
        guard !typed.trimmingCharacters(in: .whitespaces).isEmpty else { return true }
        field.stringValue = ""
        onSubmitAddress?(typed)
        return true
    }

    func setRecent(_ items: [(key: String, title: String)]) {
        list.arrangedSubviews.forEach { $0.removeFromSuperview() }
        recentHeading.isHidden = items.isEmpty
        list.isHidden = items.isEmpty
        for item in items {
            let button = NSButton(title: item.title, target: self, action: #selector(picked(_:)))
            button.bezelStyle = .recessed
            button.isBordered = false
            button.font = NSFont.systemFont(ofSize: 12)
            button.contentTintColor = SemanticColors.accent
            button.identifier = NSUserInterfaceItemIdentifier(item.key)
            button.setAccessibilityIdentifier("browser.recent.item")
            list.addArrangedSubview(button)
        }
    }

    var recentTitlesForTesting: [String] {
        list.arrangedSubviews.compactMap { ($0 as? NSButton)?.title }
    }

    @objc private func picked(_ sender: NSButton) {
        guard let key = sender.identifier?.rawValue else { return }
        onPick?(key)
    }
}
