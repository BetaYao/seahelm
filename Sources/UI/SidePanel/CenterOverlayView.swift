import AppKit

// MARK: - CenterOverlayView

/// Full-cover overlay on the center terminal panel. Title lives in the chrome
/// `TerminalHeaderView` above; this view only hosts an action toolbar + content.
/// The terminal keeps running underneath; dismiss via Esc or Close.
final class CenterOverlayView: NSView {

    // MARK: Private

    private let closeButton = NSButton()
    private let saveButton = NSButton()
    private let previewButton = NSButton()
    private let openExternallyButton = NSButton()
    private let toolbar = NSView()
    private let contentContainer = NSView()
    private let onClose: () -> Void
    private let onSave: (() -> Void)?
    private let onPreview: (() -> Void)?
    private let onOpenExternally: (() -> Void)?
    /// No toolbar, terminal-coloured, and Esc left alone: for content that is a
    /// terminal itself (First Mate), which should read like any selected pane and
    /// whose Esc belongs to the program inside it.
    private let chromeless: Bool
    /// Inside a Browser tab rather than over the
    /// terminals: Esc is left alone and ⌘S is taken only while the keyboard is
    /// in this view. `performKeyEquivalent` reaches every view in the window,
    /// so an overlay that stays on screen beside a terminal would otherwise
    /// steal both from it (vim, a TUI).
    private let embedded: Bool
    private var colorSchemeObserver: NSObjectProtocol?

    // MARK: Init

    init(
        content: NSView,
        onSave: (() -> Void)? = nil,
        onPreview: (() -> Void)? = nil,
        onOpenExternally: (() -> Void)? = nil,
        chromeless: Bool = false,
        embedded: Bool = false,
        onClose: @escaping () -> Void
    ) {
        self.chromeless = chromeless
        self.embedded = embedded
        self.onClose = onClose
        self.onSave = onSave
        self.onPreview = onPreview
        self.onOpenExternally = onOpenExternally
        super.init(frame: .zero)

        wantsLayer = true

        setupToolbar()
        setupContent(content)
        // Toolbar must sit above the content (e.g. the editor gutter) in z-order.
        addSubview(toolbar, positioned: .above, relativeTo: contentContainer)
        applyImmersion()

        colorSchemeObserver = NotificationCenter.default.addObserver(
            forName: .ghosttyColorSchemeDidChange,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.applyImmersion()
        }
    }

    deinit {
        if let colorSchemeObserver {
            NotificationCenter.default.removeObserver(colorSchemeObserver)
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyImmersion()
    }

    /// Toolbar matches `TerminalHeaderView` (Ghostty chrome). Content stays opaque
    /// so the Metal terminal underneath does not bleed through.
    private func applyImmersion() {
        let bridge = GhosttyBridge.shared
        let chromeBG = bridge.terminalChromeBackground
        let chromeFG = bridge.terminalChromeForeground

        toolbar.layer?.backgroundColor = chromeBG.cgColor
        // Root fill under the toolbar seam — same chrome so title + toolbar read as one strip.
        layer?.backgroundColor = chromeBG.cgColor

        var contentBG = NSColor.windowBackgroundColor
        effectiveAppearance.performAsCurrentDrawingAppearance {
            contentBG = SemanticColors.panel.usingColorSpace(.sRGB)?.withAlphaComponent(1.0)
                ?? NSColor.windowBackgroundColor
        }
        contentContainer.wantsLayer = true
        contentContainer.layer?.backgroundColor = (chromeless ? chromeBG : contentBG).cgColor

        let tint = chromeFG.withAlphaComponent(0.85)
        for button in [closeButton, saveButton, previewButton, openExternallyButton] {
            button.contentTintColor = tint
        }
    }

    /// Reflect the editor's dirty state on the Save button: a save icon while
    /// there is something to save, a checkmark (disabled) once saved.
    func setDirty(_ dirty: Bool) {
        Self.setSymbol(saveButton, dirty ? "square.and.arrow.down" : "checkmark",
                       label: dirty ? "Save (⌘S)" : "Saved")
        saveButton.isEnabled = dirty
    }

    /// Reflect the editor/preview mode on the Preview button: it shows what a
    /// click switches to.
    func setPreviewing(_ previewing: Bool) {
        Self.setSymbol(previewButton, previewing ? "pencil" : "eye",
                       label: previewing ? "Edit" : "Preview")
    }

    private static func setSymbol(_ button: NSButton, _ symbol: String, label: String) {
        let config = NSImage.SymbolConfiguration(pointSize: 13, weight: .medium)
        button.image = NSImage(systemSymbolName: symbol, accessibilityDescription: label)?
            .withSymbolConfiguration(config)
        button.toolTip = label
        button.setAccessibilityLabel(label)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    // MARK: Setup

    private func setupToolbar() {
        toolbar.translatesAutoresizingMaskIntoConstraints = false
        toolbar.wantsLayer = true
        toolbar.setAccessibilityIdentifier("centerOverlay.toolbar")
        addSubview(toolbar)

        toolbar.isHidden = chromeless
        NSLayoutConstraint.activate([
            toolbar.topAnchor.constraint(equalTo: topAnchor),
            toolbar.leadingAnchor.constraint(equalTo: leadingAnchor),
            toolbar.trailingAnchor.constraint(equalTo: trailingAnchor),
            toolbar.heightAnchor.constraint(equalToConstant: chromeless ? 0 : 32),
        ])

        // Icon buttons, laid out right→left: Close, Save, Preview, Open in
        // Default App. Each names itself in its tooltip.
        var leftmost: NSView?

        func addIconButton(_ button: NSButton, id: String, action: Selector) {
            button.translatesAutoresizingMaskIntoConstraints = false
            button.bezelStyle = .recessed
            button.isBordered = false
            button.imagePosition = .imageOnly
            button.title = ""
            button.target = self
            button.action = action
            button.setAccessibilityIdentifier(id)
            toolbar.addSubview(button)
            NSLayoutConstraint.activate([
                leftmost.map { button.trailingAnchor.constraint(equalTo: $0.leadingAnchor, constant: -6) }
                    ?? button.trailingAnchor.constraint(equalTo: toolbar.trailingAnchor, constant: -10),
                button.centerYAnchor.constraint(equalTo: toolbar.centerYAnchor),
                button.widthAnchor.constraint(equalToConstant: 24),
                button.heightAnchor.constraint(equalToConstant: 24),
            ])
            leftmost = button
        }

        addIconButton(closeButton, id: "centerOverlay.closeButton", action: #selector(closeButtonTapped))
        Self.setSymbol(closeButton, "xmark", label: "Close")
        if onSave != nil {
            addIconButton(saveButton, id: "centerOverlay.saveButton", action: #selector(saveButtonTapped))
            setDirty(false)
        }
        if onPreview != nil {
            addIconButton(previewButton, id: "centerOverlay.previewButton", action: #selector(previewButtonTapped))
            setPreviewing(false)
        }
        if onOpenExternally != nil {
            addIconButton(openExternallyButton, id: "centerOverlay.openExternallyButton",
                          action: #selector(openExternallyButtonTapped))
            Self.setSymbol(openExternallyButton, "arrow.up.forward.app", label: "Open in Default App")
        }
    }

    private func setupContent(_ content: NSView) {
        contentContainer.translatesAutoresizingMaskIntoConstraints = false
        contentContainer.wantsLayer = true
        addSubview(contentContainer)

        content.translatesAutoresizingMaskIntoConstraints = false
        contentContainer.addSubview(content)

        NSLayoutConstraint.activate([
            contentContainer.topAnchor.constraint(equalTo: toolbar.bottomAnchor),
            contentContainer.leadingAnchor.constraint(equalTo: leadingAnchor),
            contentContainer.trailingAnchor.constraint(equalTo: trailingAnchor),
            contentContainer.bottomAnchor.constraint(equalTo: bottomAnchor),

            content.topAnchor.constraint(equalTo: contentContainer.topAnchor),
            content.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
            content.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor),
        ])
    }

    // MARK: Actions

    @objc private func closeButtonTapped() {
        onClose()
    }

    @objc private func saveButtonTapped() {
        onSave?()
    }

    @objc private func previewButtonTapped() {
        onPreview?()
    }

    @objc private func openExternallyButtonTapped() {
        onOpenExternally?()
    }

    // MARK: Key handling

    private var keyboardIsInside: Bool {
        guard let responder = window?.firstResponder as? NSView else { return false }
        return responder === self || responder.isDescendant(of: self)
    }

    override var acceptsFirstResponder: Bool { true }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53, !chromeless, !embedded { // Esc
            onClose()
        } else {
            super.keyDown(with: event)
        }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.keyCode == 53, !chromeless, !embedded {
            onClose()
            return true
        }
        if embedded, !keyboardIsInside { return super.performKeyEquivalent(with: event) }
        // Cmd+S → save (when editable).
        if onSave != nil,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
           event.charactersIgnoringModifiers == "s" {
            onSave?()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }
}
