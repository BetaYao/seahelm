import AppKit

/// Add or edit one schedule, as a sheet over the Schedules panel. Saves with
/// `schedule.add` / `schedule.update` and shows the core's refusal inline.
final class ScheduleEditorViewController: NSViewController, NSTextFieldDelegate {
    var onSaved: (() -> Void)?

    private enum Preset: Int, CaseIterable { case daily, weekdays, weekly, monthly, once, advanced }

    private let original: ScheduleJob?
    private let text: ScheduleText
    private var repos: [(name: String, path: String)] = []
    private var agents: [(id: String, label: String)] = []

    private let nameField = NSTextField()
    private let nameError = NSTextField(labelWithString: "")
    private let typePopup = NSPopUpButton()
    private let projectPopup = NSPopUpButton()
    private let agentPopup = NSPopUpButton()
    private let presetPopup = NSPopUpButton()
    private let weekdayPopup = NSPopUpButton()
    private let dayPopup = NSPopUpButton()
    private let timePicker = NSDatePicker()
    private let oncePicker = NSDatePicker()
    private let cronField = NSTextField()
    private let briefScroll = NSTextView.scrollableTextView()
    private var briefView: NSTextView { briefScroll.documentView as! NSTextView }
    private let minutesField = NSTextField()
    private let errorLabel = NSTextField(wrappingLabelWithString: "")
    private let saveButton = NSButton()
    private let grid = NSGridView()
    private var popupsFilled = false

    init(job: ScheduleJob?, text: ScheduleText) {
        self.original = job
        self.text = text
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    override func loadView() {
        let root = NSView()
        root.setAccessibilityIdentifier("schedules.editor")
        // A sheet takes its size from the view; without a width the grid's
        // fields collapsed and the buttons ran off the right edge.
        root.widthAnchor.constraint(equalToConstant: 520).isActive = true

        let title = NSTextField(labelWithString: original == nil ? text.newTitle : text.editTitle)
        title.font = .systemFont(ofSize: 15, weight: .semibold)

        nameField.placeholderString = text.namePlaceholder
        nameField.delegate = self
        nameField.setAccessibilityIdentifier("schedules.editor.name")
        nameError.font = .systemFont(ofSize: 11)
        nameError.textColor = SemanticColors.danger
        nameError.isHidden = true
        let nameColumn = NSStackView(views: [nameField, nameError])
        nameColumn.orientation = .vertical
        nameColumn.alignment = .leading
        nameColumn.spacing = 3
        nameField.widthAnchor.constraint(equalTo: nameColumn.widthAnchor).isActive = true

        typePopup.addItems(withTitles: [text.research, text.projectTask])
        typePopup.target = self
        typePopup.action = #selector(layoutChanged)

        presetPopup.addItems(withTitles: [text.everyDay, text.weekdays, text.weekly, text.monthly, text.once, text.advanced])
        presetPopup.target = self
        presetPopup.action = #selector(layoutChanged)
        weekdayPopup.addItems(withTitles: text.weekdayNames())
        dayPopup.addItems(withTitles: (1...31).map(text.dayOfMonth))
        timePicker.datePickerStyle = .textFieldAndStepper
        timePicker.datePickerElements = .hourMinute
        oncePicker.datePickerStyle = .textFieldAndStepper
        oncePicker.datePickerElements = [.yearMonthDay, .hourMinute]
        cronField.placeholderString = text.cronPlaceholder
        cronField.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        let timeRow = NSStackView(views: [presetPopup, weekdayPopup, dayPopup, timePicker, oncePicker])
        timeRow.orientation = .horizontal
        timeRow.spacing = 6

        briefView.isRichText = false
        briefView.font = .systemFont(ofSize: 13)
        briefView.isAutomaticQuoteSubstitutionEnabled = false
        briefView.isAutomaticDashSubstitutionEnabled = false
        briefView.textContainerInset = NSSize(width: 4, height: 6)
        briefView.setAccessibilityIdentifier("schedules.editor.brief")
        briefScroll.borderType = .bezelBorder
        briefScroll.translatesAutoresizingMaskIntoConstraints = false
        briefScroll.heightAnchor.constraint(equalToConstant: 110).isActive = true

        minutesField.formatter = {
            let f = NumberFormatter()
            f.allowsFloats = false
            f.minimum = 1
            f.maximum = 1440
            return f
        }()
        minutesField.widthAnchor.constraint(equalToConstant: 60).isActive = true
        minutesField.alignment = .right
        let minutesRow = NSStackView(views: [minutesField, NSTextField(labelWithString: text.minutesUnit)])
        minutesRow.orientation = .horizontal
        minutesRow.spacing = 6

        grid.addRow(with: [formLabel(text.name), nameColumn])
        grid.addRow(with: [formLabel(text.type), typePopup])
        grid.addRow(with: [formLabel(text.project), projectPopup])
        grid.addRow(with: [formLabel(text.agent), agentPopup])
        grid.addRow(with: [formLabel(text.time), timeRow])
        grid.addRow(with: [NSGridCell.emptyContentView, cronField])
        grid.addRow(with: [formLabel(text.brief), briefScroll])
        grid.addRow(with: [formLabel(text.maxMinutes), minutesRow])
        grid.rowSpacing = 10
        grid.columnSpacing = 10
        grid.column(at: 0).xPlacement = .trailing
        grid.rowAlignment = .firstBaseline
        grid.row(at: 6).rowAlignment = .none
        grid.row(at: 6).yPlacement = .top
        grid.row(at: 0).rowAlignment = .none
        grid.row(at: 0).yPlacement = .top
        grid.column(at: 0).width = 84
        // Fields fill the column (popups and the time row keep their own width).
        for row in [0, 5, 6] { grid.cell(atColumnIndex: 1, rowIndex: row).xPlacement = .fill }

        errorLabel.font = .systemFont(ofSize: 11)
        errorLabel.textColor = SemanticColors.danger
        errorLabel.isHidden = true
        errorLabel.setAccessibilityIdentifier("schedules.editor.error")

        let cancel = NSButton(title: text.cancel, target: self, action: #selector(cancelClicked))
        cancel.keyEquivalent = "\u{1b}"
        saveButton.title = text.save
        saveButton.bezelStyle = .rounded
        saveButton.keyEquivalent = "\r"
        saveButton.target = self
        saveButton.action = #selector(saveClicked)
        saveButton.setAccessibilityIdentifier("schedules.editor.save")
        cancel.bezelStyle = .rounded
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        let buttons = NSStackView(views: [spacer, cancel, saveButton])
        buttons.orientation = .horizontal
        buttons.spacing = 8

        let stack = NSStackView(views: [title, grid, errorLabel, buttons])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 14
        stack.edgeInsets = NSEdgeInsets(top: 20, left: 20, bottom: 20, right: 20)
        stack.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: root.topAnchor),
            stack.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            grid.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -40),
            buttons.widthAnchor.constraint(equalTo: grid.widthAnchor),
            errorLabel.widthAnchor.constraint(equalTo: grid.widthAnchor),
        ])
        view = root

        fill()
        loadOptions()
    }

    private func formLabel(_ s: String) -> NSTextField {
        let l = NSTextField(labelWithString: s)
        l.alignment = .right
        return l
    }

    // MARK: - Filling in

    private func fill() {
        let job = original ?? ScheduleJob(name: "", cron: "0 9 * * *", at: nil, brief: "", enabled: true)
        nameField.stringValue = job.name
        nameField.isEditable = original == nil
        nameField.isEnabled = original == nil
        typePopup.selectItem(at: job.kind == .project ? 1 : 0)
        briefView.string = job.brief
        minutesField.integerValue = job.maxMinutes

        let calendar = Calendar.current
        func clock(_ h: Int, _ m: Int) -> Date {
            calendar.date(bySettingHour: h, minute: m, second: 0, of: Date()) ?? Date()
        }
        timePicker.dateValue = clock(9, 0)
        oncePicker.dateValue = calendar.date(byAdding: .hour, value: 1, to: Date()) ?? Date()
        let preset: Preset
        switch ScheduleTiming(cron: job.cron, at: job.at) {
        case .daily(let h, let m):
            preset = .daily; timePicker.dateValue = clock(h, m)
        case .weekdays(let h, let m):
            preset = .weekdays; timePicker.dateValue = clock(h, m)
        case .weekly(let d, let h, let m):
            preset = .weekly; timePicker.dateValue = clock(h, m); weekdayPopup.selectItem(at: d)
        case .monthly(let d, let h, let m):
            preset = .monthly; timePicker.dateValue = clock(h, m); dayPopup.selectItem(at: d - 1)
        case .once(let at):
            preset = .once
            if let date = ScheduleTiming.date(fromAt: at) { oncePicker.dateValue = date }
        case .cron(let text):
            preset = .advanced; cronField.stringValue = text
        }
        presetPopup.selectItem(at: preset.rawValue)
        populatePopups()
        layoutChanged()
    }

    private func loadOptions() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let options = CoreSchedules.options()
            DispatchQueue.main.async {
                guard let self else { return }
                self.repos = options.repos
                self.agents = options.agents
                self.populatePopups()
            }
        }
    }

    /// Project and agent popups, keeping what is picked (or the job's own
    /// values, which may not be in the core's lists).
    private func populatePopups() {
        let pickedRepo = popupsFilled ? projectPopup.selectedItem?.representedObject as? String : original?.repo
        let pickedAgent = popupsFilled ? agentPopup.selectedItem?.representedObject as? String : original?.agent
        popupsFilled = true

        var repoList = repos
        if let pickedRepo, !repoList.contains(where: { $0.path == pickedRepo }) {
            repoList.append((URL(fileURLWithPath: pickedRepo).lastPathComponent, pickedRepo))
        }
        let counts = Dictionary(grouping: repoList, by: \.name).mapValues(\.count)
        projectPopup.removeAllItems()
        for repo in repoList {
            // Same-named projects are told apart by their path.
            let title = counts[repo.name, default: 0] > 1 ? "\(repo.name) — \(repo.path)" : repo.name
            projectPopup.addItem(withTitle: title)
            projectPopup.lastItem?.representedObject = repo.path
            projectPopup.lastItem?.toolTip = repo.path
        }
        if repoList.isEmpty {
            projectPopup.addItem(withTitle: text.noProjects)
            projectPopup.lastItem?.isEnabled = false
        }
        if let pickedRepo, let i = repoList.firstIndex(where: { $0.path == pickedRepo }) {
            projectPopup.selectItem(at: i)
        }

        agentPopup.removeAllItems()
        agentPopup.addItem(withTitle: text.defaultAgent)
        var agentList = agents
        if let pickedAgent, !agentList.contains(where: { $0.id == pickedAgent }) {
            agentList.append((pickedAgent, pickedAgent))
        }
        for agent in agentList {
            agentPopup.addItem(withTitle: agent.label)
            agentPopup.lastItem?.representedObject = agent.id
        }
        if let pickedAgent, let i = agentList.firstIndex(where: { $0.id == pickedAgent }) {
            agentPopup.selectItem(at: i + 1)
        }
    }

    @objc private func layoutChanged() {
        let project = typePopup.indexOfSelectedItem == 1
        grid.row(at: 2).isHidden = !project
        grid.row(at: 3).isHidden = !project
        let preset = Preset(rawValue: presetPopup.indexOfSelectedItem) ?? .daily
        weekdayPopup.isHidden = preset != .weekly
        dayPopup.isHidden = preset != .monthly
        timePicker.isHidden = preset == .once || preset == .advanced
        oncePicker.isHidden = preset != .once
        grid.row(at: 5).isHidden = preset != .advanced
    }

    func controlTextDidChange(_ obj: Notification) {
        guard (obj.object as? NSTextField) === nameField else { return }
        let name = nameField.stringValue
        nameError.stringValue = name.isEmpty || ScheduleJob.isValidName(name) ? "" : text.nameInvalid
        nameError.isHidden = nameError.stringValue.isEmpty
    }

    // MARK: - Saving

    private var timing: ScheduleTiming {
        let parts = Calendar.current.dateComponents([.hour, .minute], from: timePicker.dateValue)
        let h = parts.hour ?? 0, m = parts.minute ?? 0
        switch Preset(rawValue: presetPopup.indexOfSelectedItem) ?? .daily {
        case .daily: return .daily(hour: h, minute: m)
        case .weekdays: return .weekdays(hour: h, minute: m)
        case .weekly: return .weekly(weekday: max(0, weekdayPopup.indexOfSelectedItem), hour: h, minute: m)
        case .monthly: return .monthly(day: max(0, dayPopup.indexOfSelectedItem) + 1, hour: h, minute: m)
        case .once: return .once(at: ScheduleTiming.atString(from: oncePicker.dateValue))
        case .advanced: return .cron(cronField.stringValue)
        }
    }

    /// The job the form describes, or the first thing wrong with it.
    private func buildJob() -> Result<ScheduleJob, ScheduleError> {
        let name = nameField.stringValue.trimmingCharacters(in: .whitespaces)
        guard ScheduleJob.isValidName(name) else { return .failure(ScheduleError(message: text.nameInvalid)) }
        let brief = briefView.string.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !brief.isEmpty else { return .failure(ScheduleError(message: text.briefRequired)) }
        let timing = self.timing
        if case .cron(let c) = timing, c.trimmingCharacters(in: .whitespaces).isEmpty {
            return .failure(ScheduleError(message: text.cronRequired))
        }
        let project = typePopup.indexOfSelectedItem == 1
        let repo = projectPopup.selectedItem?.representedObject as? String
        if project, repo == nil { return .failure(ScheduleError(message: text.projectRequired)) }

        var job = ScheduleJob(
            name: name, cron: timing.cron, at: timing.at, brief: brief,
            // A new schedule starts enabled; editing keeps its switch.
            enabled: original?.enabled ?? true,
            maxMinutes: max(1, minutesField.integerValue),
            pauseAboveUsage: original?.pauseAboveUsage ?? 80,
            kind: project ? .project : .research)
        if project {
            job.repo = repo
            job.agent = agentPopup.selectedItem?.representedObject as? String
        }
        return .success(job)
    }

    @objc private func saveClicked() {
        let job: ScheduleJob
        switch buildJob() {
        case .success(let j): job = j
        case .failure(let error): showError(error.message); return
        }
        let isNew = original == nil
        saveButton.isEnabled = false
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = isNew ? CoreSchedules.add(job) : CoreSchedules.update(job)
            DispatchQueue.main.async {
                guard let self else { return }
                self.saveButton.isEnabled = true
                switch result {
                case .success:
                    self.onSaved?()
                    self.dismiss(nil)
                case .failure(let error):
                    self.showError(error.message)
                }
            }
        }
    }

    private func showError(_ message: String) {
        errorLabel.stringValue = message
        errorLabel.isHidden = false
    }

    @objc private func cancelClicked() { dismiss(nil) }
}
