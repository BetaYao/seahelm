import AppKit

/// The fleet column's Schedules panel: First Mate's research schedules and
/// project tasks (`~/.config/seahelm/first-mate/schedules.yml`), read and
/// changed through seahelm-core's `schedule.*`. Global: it does not follow
/// the selected worktree. Polls every 10 s while on screen.
final class SchedulesPanelViewController: NSViewController {
    var languageProvider: () -> IslandLanguage = { .english }
    var onTurnOnFirstMate: (() -> Void)?
    var onClose: (() -> Void)?
    /// A project task's run: its worktree, and its pane when it still has one.
    var onOpenRun: ((_ worktreePath: String, _ paneSessionKey: String?) -> Void)?
    var onOpenReport: ((String) -> Void)?

    private var text: ScheduleText { ScheduleText(language: languageProvider()) }

    private var listing: ScheduleListing?
    private var renderedLanguage: IslandLanguage?
    /// Relative times ("in 3 h") go stale; redraw at least this often.
    private var renderedAt = Date.distantPast
    private var errorMessage: String?
    private var timer: Timer?
    private(set) var isOnScreen = false
    private var fetchGeneration = 0

    private let titleLabel = NSTextField(labelWithString: "")
    private let addButton = NSButton()
    private let refreshButton = NSButton()
    private let closeButton = NSButton()
    private let banner = NSStackView()
    private let bannerLabel = NSTextField(wrappingLabelWithString: "")
    private let turnOnButton = NSButton()
    private let errorLabel = NSTextField(wrappingLabelWithString: "")
    private let listStack = NSStackView()

    private static let pollInterval: TimeInterval = 10

    var listingForTesting: ScheduleListing? { listing }

    override func loadView() {
        let root = ThemedBackgroundView()
        root.backgroundToken = .clear
        root.setAccessibilityIdentifier("schedules.view")

        let icon = NSTextField(labelWithString: "◍")
        icon.font = AppFont.mono(size: 13)
        icon.textColor = NSColor(srgbRed: 0x1f/255, green: 0xc8/255, blue: 0xda/255, alpha: 1)
        titleLabel.font = AppFont.mono(size: 12.5, weight: .bold)
        titleLabel.textColor = SemanticColors.text

        configureIcon(refreshButton, symbol: "arrow.clockwise", action: #selector(refreshClicked), id: "schedules.refresh")
        configureIcon(addButton, symbol: "plus", action: #selector(addClicked), id: "schedules.add")
        configureIcon(closeButton, symbol: "xmark", action: #selector(closeClicked), id: "schedules.close")

        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let header = NSStackView(views: [icon, titleLabel, spacer, refreshButton, addButton, closeButton])
        header.orientation = .horizontal
        header.spacing = 8
        header.alignment = .centerY
        header.edgeInsets = NSEdgeInsets(top: 0, left: 15, bottom: 0, right: 10)

        let hairline = NSView()
        hairline.wantsLayer = true
        hairline.layer?.backgroundColor = hairline.resolvedCGColor(SemanticColors.line)

        bannerLabel.font = AppFont.mono(size: 11)
        bannerLabel.textColor = SemanticColors.attention
        turnOnButton.bezelStyle = .rounded
        turnOnButton.controlSize = .small
        turnOnButton.target = self
        turnOnButton.action = #selector(turnOnClicked)
        turnOnButton.setAccessibilityIdentifier("schedules.turnOn")
        banner.setViews([bannerLabel, turnOnButton], in: .leading)
        banner.orientation = .horizontal
        banner.spacing = 8
        banner.alignment = .centerY
        banner.edgeInsets = NSEdgeInsets(top: 8, left: 15, bottom: 0, right: 12)
        banner.isHidden = true
        bannerLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        errorLabel.font = AppFont.mono(size: 11)
        errorLabel.textColor = SemanticColors.danger
        errorLabel.isHidden = true
        errorLabel.setAccessibilityIdentifier("schedules.error")

        listStack.orientation = .vertical
        listStack.alignment = .leading
        listStack.spacing = 0
        listStack.translatesAutoresizingMaskIntoConstraints = false

        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(listStack)
        let scroll = NSScrollView()
        scroll.documentView = document
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.hasVerticalScroller = true
        scroll.scrollerStyle = .overlay
        scroll.autohidesScrollers = true

        for v in [header, hairline, banner, errorLabel, scroll] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            root.addSubview(v)
        }
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: root.topAnchor, constant: 8),
            header.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            header.heightAnchor.constraint(equalToConstant: 28),

            hairline.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 6),
            hairline.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            hairline.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            hairline.heightAnchor.constraint(equalToConstant: 1),

            banner.topAnchor.constraint(equalTo: hairline.bottomAnchor),
            banner.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            banner.trailingAnchor.constraint(equalTo: root.trailingAnchor),

            errorLabel.topAnchor.constraint(equalTo: banner.bottomAnchor, constant: 6),
            errorLabel.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 15),
            errorLabel.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -12),

            scroll.topAnchor.constraint(equalTo: errorLabel.bottomAnchor, constant: 4),
            scroll.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            listStack.topAnchor.constraint(equalTo: document.topAnchor),
            listStack.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            listStack.trailingAnchor.constraint(equalTo: document.trailingAnchor),
            listStack.bottomAnchor.constraint(equalTo: document.bottomAnchor),
        ])
        view = root
        render()
    }

    private func configureIcon(_ b: NSButton, symbol: String, action: Selector, id: String) {
        b.bezelStyle = .recessed
        b.isBordered = false
        b.imagePosition = .imageOnly
        b.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 12, weight: .medium))
        b.contentTintColor = SemanticColors.muted
        b.target = self
        b.action = action
        b.setAccessibilityIdentifier(id)
        b.widthAnchor.constraint(equalToConstant: 22).isActive = true
    }

    // MARK: - On screen / polling

    /// The dashboard says whether the panel is what the left column shows.
    func setOnScreen(_ on: Bool) {
        guard on != isOnScreen else { return }
        isOnScreen = on
        timer?.invalidate()
        timer = nil
        guard on else { return }
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: Self.pollInterval, repeats: true) { [weak self] _ in
            self?.refresh()
        }
    }

    func refresh() {
        fetchGeneration &+= 1
        let generation = fetchGeneration
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = CoreSchedules.list()
            DispatchQueue.main.async {
                guard let self, self.fetchGeneration == generation else { return }
                switch result {
                case .success(let listing):
                    let changed = listing != self.listing || self.errorMessage != nil
                    self.listing = listing
                    self.errorMessage = nil
                    if changed || self.renderedLanguage != self.languageProvider()
                        || Date().timeIntervalSince(self.renderedAt) > 60 { self.render() }
                case .failure(let error):
                    self.errorMessage = error.message
                    self.render()
                }
            }
        }
    }

    /// Run a mutation off main, then show its error (if any) and re-read.
    private func perform(_ work: @escaping () -> Result<Void, ScheduleError>) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = work()
            DispatchQueue.main.async {
                guard let self else { return }
                if case .failure(let error) = result {
                    self.errorMessage = error.message
                    self.render()
                }
                self.refresh()
            }
        }
    }

    // MARK: - Rendering

    private func render() {
        guard isViewLoaded else { return }
        let text = self.text
        renderedLanguage = text.language
        renderedAt = Date()
        titleLabel.stringValue = text.title
        addButton.toolTip = text.add
        refreshButton.toolTip = text.refresh
        closeButton.toolTip = text.close
        turnOnButton.title = text.turnOn

        if let listing, !listing.firstMateRunning {
            bannerLabel.stringValue = text.firstMateOff
            turnOnButton.isHidden = false
            banner.isHidden = false
        } else if let listing, listing.firstMatePaused {
            bannerLabel.stringValue = text.firstMatePaused
            turnOnButton.isHidden = true
            banner.isHidden = false
        } else {
            banner.isHidden = true
        }
        errorLabel.stringValue = errorMessage ?? ""
        errorLabel.isHidden = errorMessage == nil

        listStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        guard let listing else { return }
        if listing.jobs.isEmpty {
            let empty = NSTextField(wrappingLabelWithString: text.empty)
            empty.font = AppFont.mono(size: 12)
            empty.textColor = SemanticColors.muted
            listStack.addArrangedSubview(padded(empty))
        }
        for job in listing.jobs {
            let row = ScheduleRowView(job: job, text: text)
            row.onToggle = { [weak self] on in self?.perform { CoreSchedules.setEnabled(job.name, on) } }
            row.onRunNow = { [weak self] in self?.perform { CoreSchedules.runNow(job.name) } }
            row.onEdit = { [weak self] in self?.presentEditor(editing: job) }
            row.onDelete = { [weak self] in self?.confirmDelete(job) }
            row.onOpenRun = { [weak self] path, key in self?.onOpenRun?(path, key) }
            row.onOpenReport = { [weak self] path in self?.onOpenReport?(path) }
            listStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: listStack.widthAnchor).isActive = true
        }
        if !listing.invalid.isEmpty {
            let note = NSTextField(wrappingLabelWithString:
                "\(text.invalidEntries) \(listing.invalid.joined(separator: ", "))")
            note.font = AppFont.mono(size: 11)
            note.textColor = SemanticColors.attention
            listStack.addArrangedSubview(padded(note))
        }
    }

    private func padded(_ label: NSTextField) -> NSView {
        let wrap = NSView()
        label.translatesAutoresizingMaskIntoConstraints = false
        wrap.addSubview(label)
        NSLayoutConstraint.activate([
            label.topAnchor.constraint(equalTo: wrap.topAnchor, constant: 14),
            label.bottomAnchor.constraint(equalTo: wrap.bottomAnchor, constant: -8),
            label.leadingAnchor.constraint(equalTo: wrap.leadingAnchor, constant: 15),
            label.trailingAnchor.constraint(equalTo: wrap.trailingAnchor, constant: -12),
        ])
        return wrap
    }

    // MARK: - Actions

    @objc private func refreshClicked() { refresh() }
    @objc private func closeClicked() { onClose?() }

    @objc private func turnOnClicked() {
        onTurnOnFirstMate?()
        // The core starts First Mate at once; read its answer shortly after.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in self?.refresh() }
    }

    @objc private func addClicked() { presentEditor(editing: nil) }

    private func presentEditor(editing job: ScheduleJob?) {
        let editor = ScheduleEditorViewController(job: job, text: text)
        editor.onSaved = { [weak self] in
            self?.errorMessage = nil
            self?.refresh()
        }
        presentAsSheet(editor)
    }

    private func confirmDelete(_ job: ScheduleJob) {
        let text = self.text
        let alert = NSAlert()
        alert.messageText = text.deleteConfirm(job.name)
        alert.informativeText = text.deleteInfo
        alert.alertStyle = .warning
        alert.addButton(withTitle: text.delete).hasDestructiveAction = true
        alert.addButton(withTitle: text.cancel)
        let remove: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.perform { CoreSchedules.remove(job.name) }
        }
        if let window = view.window {
            alert.beginSheetModal(for: window, completionHandler: remove)
        } else {
            remove(alert.runModal())
        }
    }
}

/// One schedule: name, kind, status and time; its last run; its controls.
private final class ScheduleRowView: NSView {
    var onToggle: ((Bool) -> Void)?
    var onRunNow: (() -> Void)?
    var onEdit: (() -> Void)?
    var onDelete: (() -> Void)?
    var onOpenRun: ((String, String?) -> Void)?
    var onOpenReport: ((String) -> Void)?

    private let job: ScheduleJob
    private let toggle = NSSwitch()

    init(job: ScheduleJob, text: ScheduleText) {
        self.job = job
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityIdentifier("schedules.row.\(job.name)")
        build(text)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    private func label(_ s: String, size: CGFloat = 11, weight: NSFont.Weight = .regular,
                       color: NSColor = SemanticColors.muted) -> NSTextField {
        let l = NSTextField(labelWithString: s)
        l.font = AppFont.mono(size: size, weight: weight)
        l.textColor = color
        l.lineBreakMode = .byTruncatingTail
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return l
    }

    private func linkButton(_ title: String, _ action: Selector) -> NSButton {
        let b = NSButton(title: title, target: self, action: action)
        b.bezelStyle = .recessed
        b.controlSize = .small
        b.font = AppFont.mono(size: 11)
        return b
    }

    private func build(_ text: ScheduleText) {
        let name = label(job.name, size: 12.5, weight: .bold, color: SemanticColors.text)
        let kindName = job.kind == .research
            ? text.research
            : job.repo.map { URL(fileURLWithPath: $0).lastPathComponent } ?? text.projectTask
        let badge = label(kindName, size: 10.5, weight: .medium, color: SemanticColors.accent)
        badge.wantsLayer = true
        badge.toolTip = job.kind == .project ? "\(text.projectTask): \(job.repo ?? "")" : nil
        badge.setContentCompressionResistancePriority(.defaultLow - 1, for: .horizontal)

        toggle.controlSize = .mini
        toggle.state = job.enabled && job.status == "enabled" ? .on : .off
        toggle.target = self
        toggle.action = #selector(toggled)
        toggle.setAccessibilityIdentifier("schedules.toggle.\(job.name)")

        let more = NSButton()
        more.bezelStyle = .recessed
        more.isBordered = false
        more.imagePosition = .imageOnly
        more.image = NSImage(systemSymbolName: "ellipsis", accessibilityDescription: "More")
        more.contentTintColor = SemanticColors.muted
        more.target = self
        more.action = #selector(moreClicked(_:))
        more.widthAnchor.constraint(equalToConstant: 20).isActive = true
        let menu = NSMenu()
        menu.addItem(withTitle: text.edit, action: #selector(editClicked), keyEquivalent: "").target = self
        menu.addItem(withTitle: text.delete, action: #selector(deleteClicked), keyEquivalent: "").target = self
        more.menu = menu

        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let top = NSStackView(views: [name, badge, spacer, toggle, more])
        top.orientation = .horizontal
        top.spacing = 6
        top.alignment = .centerY

        var lines: [NSView] = [top]

        let attention = job.status == "pending" || job.status == "unconfirmed"
        let status = label(text.status(job.status), color: attention ? SemanticColors.attention : SemanticColors.muted)
        let when = label(job.whenText, color: SemanticColors.text)
        when.toolTip = job.cron ?? job.at
        lines.append(row([status, label("·"), when]))

        if job.running {
            let spinner = NSProgressIndicator()
            spinner.style = .spinning
            spinner.controlSize = .mini
            spinner.startAnimation(nil)
            lines.append(row([spinner, label(text.running, color: SemanticColors.running)]))
        } else if job.status == "enabled", let next = job.nextRun {
            lines.append(label("\(text.next): \(text.when(next))"))
        }

        let brief = NSTextField(wrappingLabelWithString: job.brief)
        brief.font = AppFont.mono(size: 11)
        brief.textColor = SemanticColors.subtle
        brief.maximumNumberOfLines = 2
        brief.lineBreakMode = .byTruncatingTail
        brief.cell?.truncatesLastVisibleLine = true
        brief.toolTip = job.brief
        brief.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        lines.append(brief)

        var actions: [NSView] = [linkButton(text.runNow, #selector(runNowClicked))]
        if let last = job.lastRun {
            var parts: [String] = []
            if let started = last.started { parts.append("\(text.last): \(text.when(started))") }
            parts.append(!last.finished ? text.inProgress : last.timedOut ? text.timedOut : last.ok ? text.ok : text.failed)
            let outcome = label(parts.joined(separator: " · "),
                                color: last.finished && !last.ok ? SemanticColors.attention : SemanticColors.muted)
            lines.append(outcome)
            if let summary = last.summary, !summary.isEmpty {
                let s = label(summary.replacingOccurrences(of: "\n", with: " "), color: SemanticColors.text)
                s.toolTip = summary
                lines.append(s)
            }
            if job.kind == .project, last.worktreePath != nil {
                actions.append(linkButton(text.open, #selector(openRunClicked)))
            }
            if let report = last.report {
                let b = linkButton(text.report, #selector(openReportClicked))
                b.toolTip = report
                actions.append(b)
            }
        }
        lines.append(row(actions))

        let stack = NSStackView(views: lines)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 4
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)

        let hairline = NSView()
        hairline.wantsLayer = true
        hairline.layer?.backgroundColor = hairline.resolvedCGColor(SemanticColors.line)
        hairline.translatesAutoresizingMaskIntoConstraints = false
        addSubview(hairline)

        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 15),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            top.widthAnchor.constraint(equalTo: stack.widthAnchor),
            brief.widthAnchor.constraint(equalTo: stack.widthAnchor),
            hairline.topAnchor.constraint(equalTo: stack.bottomAnchor, constant: 10),
            hairline.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 15),
            hairline.trailingAnchor.constraint(equalTo: trailingAnchor),
            hairline.heightAnchor.constraint(equalToConstant: 1),
            hairline.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        for line in lines where line !== top && line !== brief {
            line.widthAnchor.constraint(lessThanOrEqualTo: stack.widthAnchor).isActive = true
        }
    }

    private func row(_ views: [NSView]) -> NSStackView {
        let r = NSStackView(views: views)
        r.orientation = .horizontal
        r.spacing = 5
        r.alignment = .centerY
        return r
    }

    @objc private func toggled() { onToggle?(toggle.state == .on) }
    @objc private func runNowClicked() { onRunNow?() }
    @objc private func editClicked() { onEdit?() }
    @objc private func deleteClicked() { onDelete?() }

    @objc private func moreClicked(_ sender: NSButton) {
        sender.menu?.popUp(positioning: nil, at: NSPoint(x: 0, y: sender.bounds.maxY + 4), in: sender)
    }

    @objc private func openRunClicked() {
        guard let path = job.lastRun?.worktreePath else { return }
        onOpenRun?(path, job.lastRun?.paneSessionKey)
    }

    @objc private func openReportClicked() {
        guard let report = job.lastRun?.report else { return }
        onOpenReport?(report)
    }
}
