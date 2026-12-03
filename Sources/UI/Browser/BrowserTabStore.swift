import Foundation

/// One worktree's Browser as kept across launches.
struct BrowserTabsState: Codable, Equatable {
    var tabs: [BrowserTabRecord]
    /// Index into `tabs` of the one on show.
    var active: Int?
    var recent: [BrowserTabRecord]
    /// The Browser column is shown while this worktree is selected. Kept by
    /// the store, not the pane (`BrowserPaneView.persistedState` leaves it
    /// nil): absent reads as hidden.
    var visible: Bool?

    init(tabs: [BrowserTabRecord], active: Int?, recent: [BrowserTabRecord], visible: Bool? = nil) {
        self.tabs = tabs
        self.active = active
        self.recent = recent
        self.visible = visible
    }
}

/// A Browser item on disk: `kind` plus the fields that kind needs. A record
/// of a kind this build does not know (a newer one wrote it) reads as nil and
/// is skipped, never an error.
struct BrowserTabRecord: Codable, Equatable {
    var kind: String
    var path: String?
    var worktree: String?
    var url: String?
    var owner: String?
    var repo: String?
    var number: Int?

    init(kind: String, path: String? = nil, worktree: String? = nil, url: String? = nil,
         owner: String? = nil, repo: String? = nil, number: Int? = nil) {
        self.kind = kind
        self.path = path
        self.worktree = worktree
        self.url = url
        self.owner = owner
        self.repo = repo
        self.number = number
    }

    init(_ item: BrowserPaneView.Item) {
        switch item {
        case .file(let path):
            self.init(kind: "file", path: path)
        case .change(let worktree, let path):
            self.init(kind: "change", path: path, worktree: worktree)
        case .web(_, let url):
            self.init(kind: "web", url: url?.absoluteString)
        case .pullRequests(let owner, let repo):
            self.init(kind: "prs", owner: owner, repo: repo)
        case .pullRequest(let owner, let repo, let number):
            self.init(kind: "pr", owner: owner, repo: repo, number: number)
        case .start:
            // Never written (`persistedState` leaves start pages out); reads as nothing.
            self.init(kind: "start")
        }
    }

    var item: BrowserPaneView.Item? {
        switch kind {
        case "file":
            return path.map { .file(path: $0) }
        case "change":
            guard let worktree, let path else { return nil }
            return .change(worktreePath: worktree, path: path)
        case "web":
            guard let url = url.flatMap(URL.init(string:)) else { return nil }
            return .web(url)
        case "prs":
            guard let owner, let repo else { return nil }
            return .pullRequests(owner: owner, repo: repo)
        case "pr":
            guard let owner, let repo, let number else { return nil }
            return .pullRequest(owner: owner, repo: repo, number: number)
        default:
            return nil
        }
    }
}

/// Every worktree's Browser tabs, and whether its Browser is shown, in `~/.config/seahelm/browser-tabs.json`
/// rather than config.json: they change with every tab opened, and config.json
/// is written by three copies of `Config` in this app and by other programs,
/// where a stale copy saving later would put old tabs back.
///
/// Writes are debounced; `flush()` at quit. With no file URL (unit tests)
/// nothing is read or written.
final class BrowserTabStore {
    static let shared = BrowserTabStore(
        fileURL: ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
            ? nil : Config.configDir.appendingPathComponent("browser-tabs.json")
    )

    private let fileURL: URL?
    private(set) var states: [String: BrowserTabsState]
    private var pendingSave: DispatchWorkItem?
    private let delay: TimeInterval

    init(fileURL: URL?, delay: TimeInterval = 0.5) {
        self.fileURL = fileURL
        self.delay = delay
        states = fileURL.flatMap { try? Data(contentsOf: $0) }
            .flatMap { try? JSONDecoder().decode([String: BrowserTabsState].self, from: $0) } ?? [:]
        if fileURL != nil { pruneMissing() }
    }

    func state(for worktree: String) -> BrowserTabsState? { states[worktree] }

    /// Keep `state`'s tabs for `worktree`; whether its Browser is shown stays
    /// as `setVisible` left it. An empty, hidden Browser keeps no entry.
    func set(_ state: BrowserTabsState, for worktree: String) {
        var state = state
        state.visible = states[worktree]?.visible
        store(state, for: worktree)
    }

    /// Whether the Browser column is shown while `worktree` is selected.
    func isVisible(_ worktree: String) -> Bool { states[worktree]?.visible == true }

    func setVisible(_ visible: Bool, for worktree: String) {
        var state = states[worktree] ?? BrowserTabsState(tabs: [], active: nil, recent: [])
        state.visible = visible ? true : nil
        store(state, for: worktree)
    }

    private func store(_ state: BrowserTabsState, for worktree: String) {
        let empty = state.tabs.isEmpty && state.recent.isEmpty && state.visible != true
        let next: BrowserTabsState? = empty ? nil : state
        guard states[worktree] != next else { return }
        states[worktree] = next
        scheduleSave()
    }

    /// Forget worktrees whose directory is gone (removed, or deleted by
    /// hand). Not the fleet's list: a worktree drops out of that for a while
    /// (its last pane closed, the fleet still loading) and keeps its tabs.
    /// A worktree counts as gone only while the directory it sat in is
    /// still there: a volume that has dropped out (an external disk) loses
    /// nothing.
    func pruneMissing(exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) {
        let gone = states.keys.filter { Self.isGone($0, exists: exists) }
        guard !gone.isEmpty else { return }
        gone.forEach { states.removeValue(forKey: $0) }
        scheduleSave()
    }

    /// The worktree's directory is gone while the one above it is still
    /// there — removed, not on a volume that dropped out.
    static func isGone(_ path: String,
                       exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> Bool {
        let parent = (path as NSString).deletingLastPathComponent
        return !exists(path) && exists(parent)
    }

    func flush() {
        guard let pendingSave else { return }
        pendingSave.cancel()
        self.pendingSave = nil
        write()
    }

    private func scheduleSave() {
        guard fileURL != nil else { return }
        pendingSave?.cancel()
        let work = DispatchWorkItem { [weak self] in
            self?.pendingSave = nil
            self?.write()
        }
        pendingSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    private func write() {
        guard let fileURL else { return }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        do {
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try encoder.encode(states).write(to: fileURL, options: .atomic)
        } catch {
            NSLog("Failed to save Browser tabs: \(error)")
        }
    }
}
