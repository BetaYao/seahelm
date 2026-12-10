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
        hairline.layer?.backgroundColor = hairline.resolvedCGColor(ScheduleRowView.line)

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
        banner.edgeInsets = NSEdgeInsets(top: 8, left: 0, bottom: 0, right: 0)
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
        // The window's content runs under the titlebar; without this the
        // list starts a titlebar's height below the header.
        scroll.automaticallyAdjustsContentInsets = false
        scroll.contentInsets = NSEdgeInsets(top: 4, left: 0, bottom: 8, right: 0)

        // The banner and the error take no room while hidden.
        let notices = NSStackView(views: [banner, errorLabel])
        notices.orientation = .vertical
        notices.alignment = .width
        notices.spacing = 6
        notices.edgeInsets = NSEdgeInsets(top: 0, left: 15, bottom: 0, right: 12)
        notices.detachesHiddenViews = true
        errorLabel.translatesAutoresizingMaskIntoConstraints = false
        banner.translatesAutoresizingMaskIntoConstraints = false

        for v in [header, hairline, notices, scroll] as [NSView] {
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

            notices.topAnchor.constraint(equalTo: hairline.bottomAnchor),
            notices.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            notices.trailingAnchor.constraint(equalTo: root.trailingAnchor),

            scroll.topAnchor.constraint(equalTo: notices.bottomAnchor),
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
            row.showsSeparator = job.name != listing.jobs.last?.name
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

/// One schedule, in four quiet lines: name and kind with its controls; when
/// it runs; what it does; how it last went. Actions are icons on the first
/// line and items in its ⋯ menu, not buttons on every row.
private final class ScheduleRowView: NSView {
    var onToggle: ((Bool) -> Void)?
    var onRunNow: (() -> Void)?
    var onEdit: (() -> Void)?
    var onDelete: (() -> Void)?
    var onOpenRun: ((String, String?) -> Void)?
    var onOpenReport: ((String) -> Void)?
    var showsSeparator = true { didSet { separator.isHidden = !showsSeparator } }

    /// The Files panel's hairline: a tenth of the line colour, not the line itself.
    static let line = NSColor(name: nil) { appearance in
        appearance.isDark
            ? NSColor(srgbRed: 150/255, green: 215/255, blue: 225/255, alpha: 0.10)
            : NSColor(srgbRed: 0x1f/255, green: 0x23/255, blue: 0x2b/255, alpha: 0.10)
    }

    private let job: ScheduleJob
    private let text: ScheduleText
    private let toggle = NSSwitch()
    private let separator = NSView()
    private var hoverArea: NSTrackingArea?
    private var hovered = false { didSet { needsDisplay = true } }

    init(job: ScheduleJob, text: ScheduleText) {
        self.job = job
        self.text = text
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityIdentifier("schedules.row.\(job.name)")
        build()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    // MARK: Hover

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverArea { removeTrackingArea(hoverArea) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        hoverArea = area
    }

    override func mouseEntered(with event: NSEvent) { hovered = true }
    override func mouseExited(with event: NSEvent) { hovered = false }

    override func draw(_ dirtyRect: NSRect) {
        guard hovered else { return }
        let fill = NSColor(name: nil) { a in
            a.isDark ? NSColor(white: 1, alpha: 0.035) : NSColor(white: 0, alpha: 0.03)
        }
        fill.setFill()
        NSBezierPath(roundedRect: bounds.insetBy(dx: 6, dy: 2), xRadius: 6, yRadius: 6).fill()
    }

    /// A double click edits, as the ⋯ menu's Edit does.
    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { onEdit?() } else { super.mouseDown(with: event) }
    }

    // MARK: Building

    private func label(_ s: String, size: CGFloat = 11, weight: NSFont.Weight = .regular,
                       color: NSColor = SemanticColors.muted) -> NSTextField {
        let l = NSTextField(labelWithString: s)
        l.font = AppFont.mono(size: size, weight: weight)
        l.textColor = color
        l.lineBreakMode = .byTruncatingTail
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return l
    }

    private func iconButton(_ symbol: String, tip: String, _ action: Selector, id: String) -> NSButton {
        let b = NSButton()
        b.bezelStyle = .recessed
        b.isBordered = false
        b.imagePosition = .imageOnly
        b.image = NSImage(systemSymbolName: symbol, accessibilityDescription: tip)?
            .withSymbolConfiguration(.init(pointSize: 11, weight: .medium))
        b.contentTintColor = SemanticColors.muted
        b.toolTip = tip
        b.target = self
        b.action = action
        b.setAccessibilityIdentifier(id)
        b.widthAnchor.constraint(equalToConstant: 20).isActive = true
        return b
    }

    /// The kind as a small tinted chip: Research, or the project's name.
    private func chip(_ s: String) -> NSView {
        let l = label(s, size: 10, weight: .medium, color: SemanticColors.accent)
        l.setContentCompressionResistancePriority(.defaultLow - 1, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        let box = NSView()
        box.wantsLayer = true
        box.layer?.cornerRadius = 4
        box.layer?.backgroundColor = box.resolvedCGColor(SemanticColors.accentAlpha15)
        box.addSubview(l)
        NSLayoutConstraint.activate([
            l.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 5),
            l.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -5),
            l.topAnchor.constraint(equalTo: box.topAnchor, constant: 1),
            l.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -1),
        ])
        box.setContentHuggingPriority(.required, for: .horizontal)
        box.setContentCompressionResistancePriority(.defaultLow - 1, for: .horizontal)
        return box
    }

    /// "3 天后" / "2 周前": relative only; the full time is the tooltip.
    private func relative(_ date: Date) -> String {
        let f = RelativeDateTimeFormatter()
        f.locale = Locale(identifier: text.language.isChinese ? "zh_CN" : "en_US")
        f.unitsStyle = .short
        return f.localizedString(for: date, relativeTo: Date())
    }

    private func build() {
        let enabled = job.enabled && job.status == "enabled"

        // 1 — name, kind, actions, switch
        let name = label(job.name, size: 12.5, weight: .semibold, color: SemanticColors.text)
        // The name keeps its room; the chip truncates first.
        name.setContentCompressionResistancePriority(.defaultLow + 1, for: .horizontal)
        name.toolTip = job.name
        let kindName = job.kind == .research
            ? text.research
            : job.repo.map { URL(fileURLWithPath: $0).lastPathComponent } ?? text.projectTask
        let kind = chip(kindName)
        kind.toolTip = job.kind == .project ? "\(text.projectTask): \(job.repo ?? "")" : nil

        var actions: [NSView] = []
        if job.kind == .project, job.lastRun?.worktreePath != nil {
            actions.append(iconButton("arrow.up.forward.square", tip: text.open, #selector(openRunClicked),
                                      id: "schedules.open.\(job.name)"))
        }
        if let report = job.lastRun?.report {
            let b = iconButton("doc.text", tip: text.report, #selector(openReportClicked),
                               id: "schedules.report.\(job.name)")
            b.toolTip = "\(text.report): \(report)"
            actions.append(b)
        }
        if !job.running {
            actions.append(iconButton("play.fill", tip: text.runNow, #selector(runNowClicked),
                                      id: "schedules.runNow.\(job.name)"))
        }

        let more = iconButton("ellipsis", tip: "", #selector(moreClicked(_:)), id: "schedules.more.\(job.name)")
        more.toolTip = nil
        let menu = NSMenu()
        menu.addItem(withTitle: text.edit, action: #selector(editClicked), keyEquivalent: "").target = self
        if !job.running {
            menu.addItem(withTitle: text.runNow, action: #selector(runNowClicked), keyEquivalent: "").target = self
        }
        menu.addItem(.separator())
        menu.addItem(withTitle: text.delete, action: #selector(deleteClicked), keyEquivalent: "").target = self
        more.menu = menu

        toggle.controlSize = .mini
        toggle.state = enabled ? .on : .off
        toggle.target = self
        toggle.action = #selector(toggled)
        toggle.setAccessibilityIdentifier("schedules.toggle.\(job.name)")

        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let top = NSStackView(views: [name, kind, spacer] + actions + [more, toggle])
        top.orientation = .horizontal
        top.spacing = 4
        top.setCustomSpacing(6, after: name)
        top.setCustomSpacing(8, after: more)
        top.alignment = .centerY

        var lines: [NSView] = [top]

        // 2 — when, then next run / running / why it does not run
        var timeViews: [NSView] = [label(job.whenText, color: enabled ? SemanticColors.text : SemanticColors.muted)]
        timeViews[0].toolTip = job.cron ?? job.at
        if job.running {
            let spinner = NSProgressIndicator()
            spinner.style = .spinning
            spinner.controlSize = .mini
            spinner.startAnimation(nil)
            timeViews += [label("·"), spinner, label(text.running, color: SemanticColors.running)]
        } else if enabled, let next = job.nextRun {
            let n = label("\(text.next) \(relative(next))")
            n.toolTip = text.when(next)
            timeViews += [label("·"), n]
        } else if !enabled {
            let attention = job.status == "pending" || job.status == "unconfirmed"
            timeViews += [label("·"), label(text.status(job.status),
                                            color: attention ? SemanticColors.attention : SemanticColors.muted)]
        }
        lines.append(row(timeViews))

        // 3 — what it does, one line
        let brief = label(job.brief.replacingOccurrences(of: "\n", with: " "), color: SemanticColors.subtle)
        brief.toolTip = job.brief
        lines.append(brief)

        // 4 — how it last went
        if let last = job.lastRun, last.finished {
            let (glyph, color): (String, NSColor) = last.timedOut ? ("⏱", SemanticColors.attention)
                : last.ok ? ("✓", SemanticColors.running) : ("✕", SemanticColors.danger)
            var parts: [String] = []
            if let started = last.started { parts.append(relative(started)) }
            parts.append(last.timedOut ? text.timedOut : last.ok ? text.ok : text.failed)
            var views: [NSView] = [label(glyph, color: color), label(parts.joined(separator: " · "))]
            if let summary = last.summary?.replacingOccurrences(of: "\n", with: " "), !summary.isEmpty {
                let s = label("— \(summary)", color: SemanticColors.text)
                s.toolTip = last.summary
                views.append(s)
            }
            let outcome = row(views)
            outcome.toolTip = last.started.map { "\(text.last): \(text.when($0))" }
            lines.append(outcome)
        }

        let stack = NSStackView(views: lines)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 3
        stack.setCustomSpacing(5, after: top)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)

        separator.wantsLayer = true
        separator.layer?.backgroundColor = separator.resolvedCGColor(Self.line)
        separator.translatesAutoresizingMaskIntoConstraints = false
        addSubview(separator)

        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 11),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 15),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            top.widthAnchor.constraint(equalTo: stack.widthAnchor),
            separator.topAnchor.constraint(equalTo: stack.bottomAnchor, constant: 11),
            separator.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 15),
            separator.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            separator.heightAnchor.constraint(equalToConstant: 1),
            separator.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        for line in lines where line !== top {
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
