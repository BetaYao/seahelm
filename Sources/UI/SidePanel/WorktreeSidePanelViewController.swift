import AppKit

protocol WorktreeSidePanelDelegate: AnyObject {
    func sidePanel(_ vc: WorktreeSidePanelViewController, didSelectFile path: String)
}

/// The fleet column's Files panel: the selected worktree's file tree.
final class WorktreeSidePanelViewController: NSViewController {
    private var worktreePath: String?

    weak var delegate: WorktreeSidePanelDelegate?

    /// Holds the Files content. Kept across hides so scroll position,
    /// selection and the tree's FSEvents watcher survive; rebuilt only when
    /// the worktree changes, since that state belongs to a worktree.
    private let contentView = NSView()
    private var built = false

    // Files
    private var fileTreeController: FileTreeOutlineController?
    private var fileSearchField: NSTextField?
    private var hiddenToggleButton: NSButton?
    private var showHiddenFiles = false
    /// Folder expansion state remembered per worktree, restored on return.
    private var expandedByWorktree: [String: Set<String>] = [:]
    /// Root directory enumeration is filesystem work, so keep it off the main
    /// thread. The generation guard below drops results for a worktree that
    /// is no longer selected.
    private static let filesBuildQueue = DispatchQueue(
        label: "seahelm.sidepanel.files-build",
        qos: .userInitiated
    )
    private var filesBuildGeneration = 0

    var worktreePathForTesting: String? { worktreePath }

    init(worktreePath: String?) {
        self.worktreePath = worktreePath
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override func loadView() {
        let root = ThemedBackgroundView()
        // Clear — same glass as First Mate / Dashboard overview.
        root.backgroundToken = .clear
        root.setAccessibilityIdentifier("sidePanel.view")

        contentView.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(contentView)

        NSLayoutConstraint.activate([
            contentView.topAnchor.constraint(equalTo: root.topAnchor),
            contentView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            contentView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            contentView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])

        view = root
        showFiles()
    }

    // MARK: - Shared chrome (matches DashboardOverviewView)

    private static let sea = NSColor(srgbRed: 0x1f/255, green: 0xc8/255, blue: 0xda/255, alpha: 1)
    private static let ink: NSColor = SemanticColors.text
    private static let inkDim: NSColor = SemanticColors.muted
    private static let inkFaint: NSColor = SemanticColors.subtle
    private static let line = NSColor(name: nil) { appearance in
        appearance.isDark
            ? NSColor(srgbRed: 150/255, green: 215/255, blue: 225/255, alpha: 0.10)
            : NSColor(srgbRed: 0x1f/255, green: 0x23/255, blue: 0x2b/255, alpha: 0.10)
    }

    /// `◍ Title` + optional subtitle + hairline — same rhythm as First Mate.
    private func makePaneHeader(title: String, subtitle: String = "", subtitleToolTip: String? = nil,
                                trailingView: NSView? = nil) -> NSView {
        let icon = NSTextField(labelWithString: "◍")
        icon.font = AppFont.mono(size: 13)
        icon.textColor = Self.sea

        let titleLabel = NSTextField(labelWithString: title)
        titleLabel.font = AppFont.mono(size: 12.5, weight: .bold)
        titleLabel.textColor = Self.ink

        let subLabel = NSTextField(labelWithString: subtitle)
        subLabel.font = AppFont.mono(size: 11)
        subLabel.textColor = Self.inkFaint
        subLabel.isHidden = subtitle.isEmpty
        subLabel.toolTip = subtitleToolTip
        // The subtitle gives way first in a narrow panel, not the title.
        subLabel.lineBreakMode = .byTruncatingTail
        subLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let row = NSStackView(views: [icon, titleLabel, subLabel])
        row.orientation = .horizontal
        row.spacing = 10
        row.alignment = .firstBaseline
        row.translatesAutoresizingMaskIntoConstraints = false

        let hairline = NSView()
        hairline.wantsLayer = true
        hairline.layer?.backgroundColor = hairline.resolvedCGColor(Self.line)
        hairline.translatesAutoresizingMaskIntoConstraints = false

        let wrap = NSView()
        wrap.translatesAutoresizingMaskIntoConstraints = false
        wrap.addSubview(row)
        wrap.addSubview(hairline)
        var constraints = [
            row.topAnchor.constraint(equalTo: wrap.topAnchor, constant: 13),
            row.leadingAnchor.constraint(equalTo: wrap.leadingAnchor, constant: 15),

            hairline.topAnchor.constraint(equalTo: row.bottomAnchor, constant: 11),
            hairline.leadingAnchor.constraint(equalTo: wrap.leadingAnchor),
            hairline.trailingAnchor.constraint(equalTo: wrap.trailingAnchor),
            hairline.heightAnchor.constraint(equalToConstant: 1),
            hairline.bottomAnchor.constraint(equalTo: wrap.bottomAnchor),
        ]
        if let trailingView {
            trailingView.translatesAutoresizingMaskIntoConstraints = false
            wrap.addSubview(trailingView)
            constraints += [
                row.trailingAnchor.constraint(lessThanOrEqualTo: trailingView.leadingAnchor, constant: -10),
                trailingView.trailingAnchor.constraint(equalTo: wrap.trailingAnchor, constant: -12),
                trailingView.centerYAnchor.constraint(equalTo: row.centerYAnchor),
                trailingView.widthAnchor.constraint(equalToConstant: 24),
                trailingView.heightAnchor.constraint(equalToConstant: 24),
            ]
        } else {
            constraints.append(row.trailingAnchor.constraint(lessThanOrEqualTo: wrap.trailingAnchor, constant: -15))
        }
        NSLayoutConstraint.activate(constraints)
        return wrap
    }

    func setWorktree(_ path: String?) {
        guard path != worktreePath else { return }
        captureExpansion()
        worktreePath = path
        // Mounted content belongs to the previous worktree — discard it.
        filesBuildGeneration &+= 1
        contentView.subviews.forEach { $0.removeFromSuperview() }
        built = false
        fileTreeController = nil
        fileSearchField = nil
        hiddenToggleButton = nil
        if isViewLoaded { showFiles() }
    }

    /// Remember the current worktree's folder expansion before tearing the tree down.
    /// Skip while filtering — search expands many rows that must not pollute the
    /// per-worktree expansion memory (or stall worktree switches scanning them).
    private func captureExpansion() {
        guard let path = worktreePath, let controller = fileTreeController else { return }
        guard !controller.isFiltering else { return }
        expandedByWorktree[path] = controller.currentExpandedPaths()
    }

    func handleFileSelection(_ path: String) {
        delegate?.sidePanel(self, didSelectFile: path)
    }

    /// Build the Files content the first time only.
    private func showFiles() {
        guard !built else { return }
        built = true
        guard let path = worktreePath else {
            let header = makePaneHeader(title: "Files")
            contentView.addSubview(header)
            NSLayoutConstraint.activate([
                header.topAnchor.constraint(equalTo: contentView.topAnchor),
                header.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
                header.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            ])
            showPlaceholder("No worktree selected", identifier: "sidePanel.emptyPlaceholder", below: header)
            return
        }
        showFilesLoadingState()
        scheduleFilesTabBuild(path)
    }

    /// Show a cheap interim view while the filesystem is being enumerated. The
    /// worktree switch can therefore return to the event loop immediately
    /// instead of constructing the entire Files tab in the click handler.
    private func showFilesLoadingState() {
        contentView.subviews.forEach { $0.removeFromSuperview() }
        fileTreeController = nil
        fileSearchField = nil
        hiddenToggleButton = nil

        let header = makePaneHeader(title: "Files")
        contentView.addSubview(header)
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: contentView.topAnchor),
            header.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
        ])
        showPlaceholder("Loading files…", identifier: "sidePanel.filesLoading", below: header)
    }

    private func scheduleFilesTabBuild(_ path: String) {
        filesBuildGeneration &+= 1
        let generation = filesBuildGeneration
        let showHidden = showHiddenFiles
        let expanded = expandedByWorktree[path] ?? []

        Self.filesBuildQueue.async {
            let rootNodes = FileTreeOutlineController.listChildren(
                of: URL(fileURLWithPath: path),
                showHidden: showHidden
            )
            DispatchQueue.main.async { [weak self] in
                guard let self,
                      self.filesBuildGeneration == generation,
                      self.worktreePath == path else { return }
                self.presentFilesTab(
                    path,
                    rootNodes: rootNodes,
                    expandedPaths: expanded
                )
            }
        }
    }

    private func presentFilesTab(
        _ path: String,
        rootNodes: [FileTreeNode],
        expandedPaths: Set<String>
    ) {
        contentView.subviews.forEach { $0.removeFromSuperview() }
        fileTreeController = nil
        fileSearchField = nil
        hiddenToggleButton = nil
        showFilesTab(path, initialRootNodes: rootNodes)

        // Expansion can cause lazy child directory reads and outline layout.
        // Let the newly-mounted tab paint before restoring it.
        guard let controller = fileTreeController else { return }
        DispatchQueue.main.async { [weak self, weak controller] in
            guard let self, let controller,
                  self.fileTreeController === controller,
                  self.worktreePath == path else { return }
            controller.restoreExpansion(expandedPaths)
        }
    }


    private func showFilesTab(_ path: String, initialRootNodes: [FileTreeNode]) {
        let controller = FileTreeOutlineController(
            rootPath: path,
            showHidden: showHiddenFiles,
            initialRootNodes: initialRootNodes
        )
        controller.onSelectFile = { [weak self] filePath in
            self?.handleFileSelection(filePath)
        }
        fileTreeController = controller

        let header = makePaneHeader(title: "Files")

        // Search row: separate magnifier + text field (borderless NSSearchField
        // collapses its icon onto the placeholder and breaks hit-testing).
        let searchRow = NSView()
        searchRow.translatesAutoresizingMaskIntoConstraints = false

        let magnifier = NSImageView()
        magnifier.image = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 12, weight: .regular))
        magnifier.contentTintColor = Self.inkDim
        magnifier.translatesAutoresizingMaskIntoConstraints = false

        let searchField = NSTextField(string: "")
        searchField.isEditable = true
        searchField.isSelectable = true
        searchField.isBordered = false
        searchField.isBezeled = false
        searchField.drawsBackground = false
        searchField.focusRingType = .none
        searchField.font = AppFont.mono(size: 12)
        searchField.textColor = Self.ink
        searchField.placeholderAttributedString = NSAttributedString(
            string: "Search files",
            attributes: [
                .foregroundColor: Self.inkDim,
                .font: AppFont.mono(size: 12),
            ]
        )
        searchField.delegate = self
        searchField.translatesAutoresizingMaskIntoConstraints = false
        searchField.setAccessibilityIdentifier("sidePanel.fileSearch")
        self.fileSearchField = searchField

        let hiddenToggle = NSButton()
        hiddenToggle.bezelStyle = .recessed
        hiddenToggle.isBordered = false
        hiddenToggle.imagePosition = .imageOnly
        hiddenToggle.image = NSImage(systemSymbolName: showHiddenFiles ? "eye" : "eye.slash",
                                     accessibilityDescription: "Toggle hidden files")
        hiddenToggle.contentTintColor = Self.inkDim
        hiddenToggle.target = self
        hiddenToggle.action = #selector(toggleHiddenFiles(_:))
        hiddenToggle.translatesAutoresizingMaskIntoConstraints = false
        hiddenToggle.toolTip = "Show/Hide hidden files"
        hiddenToggle.setAccessibilityIdentifier("sidePanel.toggleHidden")
        self.hiddenToggleButton = hiddenToggle

        searchRow.addSubview(magnifier)
        searchRow.addSubview(searchField)
        searchRow.addSubview(hiddenToggle)

        let scrollView = NSScrollView()
        scrollView.documentView = controller.outlineView
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.scrollerStyle = .overlay
        scrollView.autohidesScrollers = true
        scrollView.translatesAutoresizingMaskIntoConstraints = false

        contentView.addSubview(header)
        contentView.addSubview(searchRow)
        contentView.addSubview(scrollView)

        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: contentView.topAnchor),
            header.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),

            searchRow.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 10),
            searchRow.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 12),
            searchRow.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -12),
            searchRow.heightAnchor.constraint(equalToConstant: 26),

            magnifier.leadingAnchor.constraint(equalTo: searchRow.leadingAnchor),
            magnifier.centerYAnchor.constraint(equalTo: searchRow.centerYAnchor),
            magnifier.widthAnchor.constraint(equalToConstant: 14),
            magnifier.heightAnchor.constraint(equalToConstant: 14),

            searchField.leadingAnchor.constraint(equalTo: magnifier.trailingAnchor, constant: 6),
            searchField.trailingAnchor.constraint(equalTo: hiddenToggle.leadingAnchor, constant: -6),
            searchField.centerYAnchor.constraint(equalTo: searchRow.centerYAnchor),

            hiddenToggle.trailingAnchor.constraint(equalTo: searchRow.trailingAnchor),
            hiddenToggle.centerYAnchor.constraint(equalTo: searchRow.centerYAnchor),
            hiddenToggle.widthAnchor.constraint(equalToConstant: 22),

            scrollView.topAnchor.constraint(equalTo: searchRow.bottomAnchor, constant: 8),
            scrollView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 6),
            scrollView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -6),
            scrollView.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
        ])

    }

    @objc private func toggleHiddenFiles(_ sender: NSButton) {
        showHiddenFiles.toggle()
        fileTreeController?.showHidden = showHiddenFiles
        sender.image = NSImage(systemSymbolName: showHiddenFiles ? "eye" : "eye.slash",
                               accessibilityDescription: "Toggle hidden files")
    }

    private func showPlaceholder(_ message: String, identifier: String, below header: NSView? = nil) {
        let label = NSTextField(labelWithString: message)
        label.font = AppFont.mono(size: 12)
        label.textColor = Self.inkDim
        label.alignment = .center
        label.maximumNumberOfLines = 0
        label.lineBreakMode = .byWordWrapping
        label.setAccessibilityIdentifier(identifier)
        label.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(label)
        if let header {
            NSLayoutConstraint.activate([
                label.centerXAnchor.constraint(equalTo: contentView.centerXAnchor),
                label.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 40),
                label.leadingAnchor.constraint(greaterThanOrEqualTo: contentView.leadingAnchor, constant: 16),
                label.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -16),
            ])
        } else {
            NSLayoutConstraint.activate([
                label.centerXAnchor.constraint(equalTo: contentView.centerXAnchor),
                label.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
                label.leadingAnchor.constraint(greaterThanOrEqualTo: contentView.leadingAnchor, constant: 16),
                label.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -16),
            ])
        }
    }
}

// MARK: - File search

extension WorktreeSidePanelViewController: NSTextFieldDelegate {
    func controlTextDidChange(_ obj: Notification) {
        guard let field = obj.object as? NSTextField, field === fileSearchField else { return }
        fileTreeController?.filterText = field.stringValue
    }
}
