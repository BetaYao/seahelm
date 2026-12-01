import AppKit

/// A pull request in a Browser tab: its title and a way to the repository's
/// PR list over the files it changes (`DiffReviewView` on GitHub's file
/// list). Loads on creation; a reopened PR is a new view, so it is read again.
final class PRDiffView: NSView {
    /// The PR's own title arrived ("#12 Fix the thing").
    var onTitle: ((String) -> Void)?
    /// "All Pull Requests".
    var onShowList: (() -> Void)?

    private let service: GitHubPRService
    private let number: Int
    private let titleLabel = NSTextField(labelWithString: "")
    private let body = NSView()
    private var loadTask: Task<Void, Never>?

    init(service: GitHubPRService, number: Int) {
        self.service = service
        self.number = number
        super.init(frame: .zero)
        setAccessibilityIdentifier("browser.pr")
        setup()
        load()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not supported") }

    deinit { loadTask?.cancel() }

    private func setup() {
        titleLabel.stringValue = "#\(number)"
        titleLabel.font = NSFont.systemFont(ofSize: 12, weight: .semibold)
        titleLabel.lineBreakMode = .byTruncatingTail
        titleLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let listButton = NSButton(title: "All Pull Requests", target: self, action: #selector(showList))
        listButton.bezelStyle = .recessed
        listButton.controlSize = .small
        listButton.setAccessibilityIdentifier("browser.pr.list")

        let bar = NSStackView(views: [titleLabel, listButton])
        bar.orientation = .horizontal
        bar.spacing = 8
        bar.edgeInsets = NSEdgeInsets(top: 0, left: 10, bottom: 0, right: 10)
        bar.translatesAutoresizingMaskIntoConstraints = false

        body.translatesAutoresizingMaskIntoConstraints = false
        addSubview(bar)
        addSubview(body)
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: topAnchor),
            bar.leadingAnchor.constraint(equalTo: leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: trailingAnchor),
            bar.heightAnchor.constraint(equalToConstant: 30),
            body.topAnchor.constraint(equalTo: bar.bottomAnchor),
            body.leadingAnchor.constraint(equalTo: leadingAnchor),
            body.trailingAnchor.constraint(equalTo: trailingAnchor),
            body.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])

        let spinner = NSProgressIndicator()
        spinner.style = .spinning
        spinner.controlSize = .regular
        spinner.startAnimation(nil)
        show(spinner, centered: true)
    }

    @objc private func showList() { onShowList?() }

    private func load() {
        let service = service, number = number
        loadTask = Task { [weak self] in
            async let pr = try? service.getPR(number: number)
            do {
                let files = try await service.listPRFiles(number: number)
                let snapshot = GitHubDiffAdapter.snapshot(from: files)
                let loaded = await pr
                try Task.checkCancellation()
                await MainActor.run {
                    guard let self else { return }
                    if let loaded { self.setTitle("#\(loaded.number) \(loaded.title)") }
                    let diff = DiffReviewView(worktreePath: "") { snapshot }
                    self.show(diff, centered: false)
                }
            } catch is CancellationError {
                return
            } catch {
                await MainActor.run {
                    guard let self else { return }
                    let label = NSTextField(wrappingLabelWithString: "Failed to load PR: \(error.localizedDescription)")
                    label.textColor = Theme.textSecondary
                    label.alignment = .center
                    self.show(label, centered: true)
                }
            }
        }
    }

    private func setTitle(_ title: String) {
        titleLabel.stringValue = title
        onTitle?(title)
    }

    private func show(_ view: NSView, centered: Bool) {
        body.subviews.forEach { $0.removeFromSuperview() }
        view.translatesAutoresizingMaskIntoConstraints = false
        body.addSubview(view)
        if centered {
            NSLayoutConstraint.activate([
                view.centerXAnchor.constraint(equalTo: body.centerXAnchor),
                view.centerYAnchor.constraint(equalTo: body.centerYAnchor),
                view.widthAnchor.constraint(lessThanOrEqualTo: body.widthAnchor, constant: -32),
            ])
        } else {
            NSLayoutConstraint.activate([
                view.topAnchor.constraint(equalTo: body.topAnchor),
                view.leadingAnchor.constraint(equalTo: body.leadingAnchor),
                view.trailingAnchor.constraint(equalTo: body.trailingAnchor),
                view.bottomAnchor.constraint(equalTo: body.bottomAnchor),
            ])
        }
    }
}
