import AppKit
import CoreServices

// MARK: - DirectoryWatcher

/// Recursively watches a directory subtree via FSEvents and reports changed
/// paths (coalesced) on a background queue. Used to keep the file tree in sync
/// with external writes (agents, Finder, git).
final class DirectoryWatcher {
    private var stream: FSEventStreamRef?
    private let onChange: ([String]) -> Void
    private let queue = DispatchQueue(label: "seahelm.filetree.watcher")

    /// Directories whose churn can never change what the tree should show, and
    /// which produce most of the events in a worktree being built in. A single
    /// `npm install` or `xcodebuild` writes tens of thousands of files into
    /// these; the tree only needs to know that something outside them changed.
    static let ignoredDirectories = [".git", "node_modules", ".build", "DerivedData"]

    /// Whether a batch of changed paths contains anything the tree should redraw
    /// for. Pure so the filter can be tested without a live stream.
    static func hasRelevantChange(in paths: [String]) -> Bool {
        paths.contains { path in
            !ignoredDirectories.contains { dir in
                path.contains("/\(dir)/") || path.hasSuffix("/\(dir)")
            }
        }
    }

    /// Returns nil if the FSEvents stream could not be created.
    init?(path: String, onChange: @escaping ([String]) -> Void) {
        self.onChange = onChange

        var context = FSEventStreamContext(
            version: 0,
            info: Unmanaged.passUnretained(self).toOpaque(),
            retain: nil, release: nil, copyDescription: nil
        )
        // Directory granularity, not `kFSEventStreamCreateFlagFileEvents`. The
        // tree reloads a directory as a unit, so per-file events bought nothing
        // and cost one event per file written — with a build running in the
        // worktree that is the difference between a handful of events and tens
        // of thousands, all of which fseventsd has to record and deliver.
        let flags = UInt32(
            kFSEventStreamCreateFlagNoDefer
            | kFSEventStreamCreateFlagUseCFTypes
        )
        let callback: FSEventStreamCallback = { _, info, numEvents, eventPaths, _, _ in
            guard let info else { return }
            let watcher = Unmanaged<DirectoryWatcher>.fromOpaque(info).takeUnretainedValue()
            let paths = (unsafeBitCast(eventPaths, to: NSArray.self) as? [String]) ?? []
            guard numEvents > 0, DirectoryWatcher.hasRelevantChange(in: paths) else { return }
            watcher.onChange(paths)
        }
        guard let stream = FSEventStreamCreate(
            kCFAllocatorDefault, callback, &context, [path] as CFArray,
            FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
            0.3, flags
        ) else { return nil }

        self.stream = stream
        FSEventStreamSetDispatchQueue(stream, queue)
        FSEventStreamStart(stream)
    }

    func stop() {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        self.stream = nil
    }

    deinit { stop() }
}

// MARK: - FileTreeNode

final class FileTreeNode {
    let url: URL
    let isDirectory: Bool
    var children: [FileTreeNode]?

    init(url: URL, isDirectory: Bool) {
        self.url = url
        self.isDirectory = isDirectory
    }
}

// MARK: - FileTreeOutlineController

final class FileTreeOutlineController: NSObject, NSOutlineViewDataSource, NSOutlineViewDelegate, NSMenuDelegate {
    let outlineView: NSOutlineView
    var onSelectFile: ((String) -> Void)?

    private var rootPath: String?
    private var rootNodes: [FileTreeNode] = []

    /// Flat path table for search. Built off the main thread; nil until ready.
    private var pathIndex: [WorktreePathEntry] = []
    private var pathIndexGeneration = 0
    private let indexQueue = DispatchQueue(label: "seahelm.filetree.index", qos: .userInitiated)

    /// Directory listings, off the main thread (seahelm-core's `fs.dir`, or the
    /// disk when the core does not answer). Concurrent: one slow directory
    /// holds up no other.
    private let listQueue = DispatchQueue(
        label: "seahelm.filetree.list", qos: .userInitiated, attributes: .concurrent)
    /// The context menu's writes, in the order they were asked for.
    private let writeQueue = DispatchQueue(label: "seahelm.filetree.write", qos: .userInitiated)
    /// Bumped whenever the browse tree is rebuilt or listed differently, so a
    /// listing that lands late is dropped.
    private var treeGeneration = 0
    /// Folders whose listing is in flight.
    private var loading = Set<ObjectIdentifier>()
    /// Folders to open once they are on screen and listed: expansion being
    /// restored, or the folder something was just made in.
    private var pendingExpansion = Set<String>()

    /// Watches the worktree subtree so external file changes (agents writing
    /// files, Finder edits, git) refresh the tree without a manual reload.
    private var watcher: DirectoryWatcher?
    /// Debounces bursts of FSEvents into a single main-thread refresh.
    private var pendingRefresh: DispatchWorkItem?
    /// Debounces filter keystrokes before applying an in-memory match.
    private var pendingFilter: DispatchWorkItem?
    private var filterGeneration = 0
    private static let filterDebounce: TimeInterval = 0.15

    /// When true, dotfiles are listed. Toggled from the side panel / context menu.
    var showHidden: Bool = false {
        didSet {
            guard showHidden != oldValue else { return }
            // Listings made with the old setting are stale wherever they land.
            treeGeneration += 1
            // Same preserve-expansion path as refreshFromDisk — toggling
            // visibility must not collapse folders the user already opened.
            rebuildPathIndex()
            refreshListed()
        }
    }

    /// Case-insensitive name filter. Empty shows the full (lazy) tree.
    var filterText: String = "" {
        didSet {
            let trimmed = filterText.trimmingCharacters(in: .whitespaces)
            guard trimmed != oldValue.trimmingCharacters(in: .whitespaces) else { return }
            scheduleFilterApply()
        }
    }

    /// True while a non-empty filter is active (including debounce wait).
    var isFiltering: Bool {
        !filterText.trimmingCharacters(in: .whitespaces).isEmpty
    }

    init(rootPath: String, showHidden: Bool = false, initialRootNodes: [FileTreeNode]? = nil) {
        self.showHidden = showHidden
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("FileColumn"))
        column.title = "Name"
        let ov = FileOutlineView()
        ov.addTableColumn(column)
        ov.outlineTableColumn = column
        ov.headerView = nil
        ov.rowHeight = 24
        ov.style = .sourceList
        ov.backgroundColor = .clear
        ov.selectionHighlightStyle = .regular
        self.outlineView = ov
        super.init()
        ov.dataSource = self
        ov.delegate = self
        // Single click opens files / toggles folders. Arrow keys navigate
        // (built-in); Return opens; Cmd+Delete trashes — see handleKeyDown.
        ov.target = self
        ov.action = #selector(handleActivate)
        ov.onKeyDown = { [weak self] event in self?.handleKeyDown(event) ?? false }

        let menu = NSMenu()
        menu.delegate = self
        ov.menu = menu

        if let initialRootNodes {
            self.rootPath = rootPath
            self.rootNodes = initialRootNodes
            // `NSOutlineView` can cache its initial empty row model before it is
            // attached to the scroll view. Unlike `setRoot`, this async handoff
            // used to skip the reload, leaving Files blank until another action
            // (such as toggling hidden files) happened to refresh it.
            ov.reloadData()
            rebuildPathIndex()
            startWatching(rootPath)
        } else {
            setRoot(rootPath)
        }
    }

    func setRoot(_ path: String?) {
        rootPath = path
        pendingExpansion = []
        pendingFilter?.cancel()
        pendingFilter = nil
        rebuildPathIndex()
        reload()
        startWatching(path)
    }

    private func scheduleFilterApply() {
        pendingFilter?.cancel()
        filterGeneration += 1
        let generation = filterGeneration
        let work = DispatchWorkItem { [weak self] in
            self?.startFilterCompute(generation: generation)
        }
        pendingFilter = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.filterDebounce, execute: work)
    }

    private func rebuildPathIndex() {
        pathIndexGeneration += 1
        let generation = pathIndexGeneration
        guard let path = rootPath else {
            pathIndex = []
            return
        }
        let root = URL(fileURLWithPath: path)
        let showHidden = self.showHidden
        indexQueue.async { [weak self] in
            // seahelm-core's walk when it answers (`CoreGit`); the disk here otherwise.
            let entries = CoreGit.list(root: root.path, showHidden: showHidden)
                ?? WorktreePathIndex.enumerate(root: root, showHidden: showHidden)
            DispatchQueue.main.async {
                guard let self, self.pathIndexGeneration == generation else { return }
                self.pathIndex = entries
                if self.isFiltering {
                    self.filterGeneration += 1
                    self.startFilterCompute(generation: self.filterGeneration)
                }
            }
        }
    }

    /// Match + tree build off the main thread; only swap outline data on main.
    private func startFilterCompute(generation: Int) {
        guard let path = rootPath else {
            rootNodes = []
            outlineView.reloadData()
            return
        }
        let needle = filterText.trimmingCharacters(in: .whitespaces)
        if needle.isEmpty {
            // Back to lazy browse mode — one directory listing of the root.
            reload()
            return
        }

        let entries = pathIndex
        let root = URL(fileURLWithPath: path)
        indexQueue.async { [weak self] in
            let matched = WorktreePathIndex.matching(entries: entries, needle: needle)
            let tree = WorktreePathIndex.buildFilteredTree(root: root, matched: matched)
            DispatchQueue.main.async {
                guard let self, self.filterGeneration == generation else { return }
                // Needle may have cleared while we were computing.
                guard self.isFiltering else { return }
                self.rootNodes = tree
                self.outlineView.reloadData()
                // Filtered tree is already capped; one expand-all is cheaper than
                // hundreds of individual expandItem calls.
                if !tree.isEmpty {
                    self.outlineView.expandItem(nil, expandChildren: true)
                }
            }
        }
    }

    /// Apply the current filter against the in-memory path index (main thread
    /// entry used by reload/refresh; heavy work still hops to `indexQueue`).
    private func applyFilterFromIndex() {
        filterGeneration += 1
        startFilterCompute(generation: filterGeneration)
    }

    // MARK: - Filesystem watching

    private func startWatching(_ path: String?) {
        pendingRefresh?.cancel()
        pendingRefresh = nil
        watcher?.stop()
        watcher = nil
        guard let path else { return }
        watcher = DirectoryWatcher(path: path) { [weak self] _ in
            // The watcher already dropped batches that were only build or .git
            // churn, so anything arriving here is worth a redraw.
            self?.scheduleExternalRefresh()
        }
    }

    /// Coalesce a burst of external changes into one refresh on the main thread,
    /// preserving folder expansion and the current selection.
    private func scheduleExternalRefresh() {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.pendingRefresh?.cancel()
            let work = DispatchWorkItem { [weak self] in self?.refreshFromDisk() }
            self.pendingRefresh = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2, execute: work)
        }
    }

    private func refreshFromDisk() {
        rebuildPathIndex()
        refreshListed()
    }

    /// A fresh browse tree: the root listed again off the main thread, nothing
    /// open but what `pendingExpansion` asks for.
    private func reload() {
        if isFiltering {
            applyFilterFromIndex()
            return
        }
        treeGeneration += 1
        loading.removeAll()
        guard let path = rootPath else {
            rootNodes = []
            outlineView.reloadData()
            return
        }
        let generation = treeGeneration
        let root = URL(fileURLWithPath: path)
        let showHidden = self.showHidden
        listQueue.async { [weak self] in
            let nodes = Self.listChildren(of: root, showHidden: showHidden)
            DispatchQueue.main.async {
                guard let self, self.treeGeneration == generation, !self.isFiltering else { return }
                self.rootNodes = nodes
                self.outlineView.reloadData()
                self.expandPendingRows()
            }
        }
    }

    /// The root and every folder already listed are listed again off the main
    /// thread, then swapped in at once: nodes still there are kept, with what
    /// was listed under them, so open folders and the selection stay as they
    /// were and nothing blinks empty meanwhile (skipped while filtering —
    /// search owns the tree then). `dir`, when given, is opened afterwards.
    private func refreshListed(thenExpand dir: URL? = nil) {
        if isFiltering {
            applyFilterFromIndex()
            return
        }
        guard let path = rootPath else {
            reload()
            return
        }
        let root = URL(fileURLWithPath: path)
        if let dir, Self.key(dir) != Self.key(root) {
            pendingExpansion.insert(Self.key(dir))
        }
        var dirs = [root]
        Self.forEachListed(rootNodes) { dirs.append($0.url) }
        let generation = treeGeneration
        let showHidden = self.showHidden
        listQueue.async { [weak self] in
            var listings: [String: [FileTreeNode]] = [:]
            for dir in dirs {
                listings[Self.key(dir)] = Self.listChildren(of: dir, showHidden: showHidden)
            }
            DispatchQueue.main.async {
                guard let self, self.treeGeneration == generation, !self.isFiltering else { return }
                self.apply(listings, root: root)
            }
        }
    }

    private func apply(_ listings: [String: [FileTreeNode]], root: URL) {
        let expanded = currentExpandedPaths()
        let selectedPath = (outlineView.item(atRow: outlineView.selectedRow) as? FileTreeNode)
            .map { Self.key($0.url) }
        if let fresh = listings[Self.key(root)] {
            rootNodes = Self.merge(rootNodes, fresh)
        }
        Self.mergeListed(rootNodes, listings)
        outlineView.reloadData()
        restoreExpansion(expanded)
        if let selectedPath, let node = findNode(for: URL(fileURLWithPath: selectedPath)) {
            let row = outlineView.row(forItem: node)
            if row >= 0 { outlineView.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false) }
        }
    }

    /// Lists `node` off the main thread; its rows go in when the listing lands.
    private func load(_ node: FileTreeNode) {
        let id = ObjectIdentifier(node)
        guard node.children == nil, !loading.contains(id) else { return }
        loading.insert(id)
        let generation = treeGeneration
        let url = node.url
        let showHidden = self.showHidden
        listQueue.async { [weak self] in
            let children = Self.listChildren(of: url, showHidden: showHidden)
            DispatchQueue.main.async {
                guard let self else { return }
                self.loading.remove(id)
                guard node.children == nil else { return }
                guard self.treeGeneration == generation else {
                    // Listed for a tree since rebuilt (hidden files toggled):
                    // again, if it is still on screen.
                    if self.outlineView.row(forItem: node) >= 0 { self.load(node) }
                    return
                }
                node.children = children
                guard self.outlineView.row(forItem: node) >= 0 else { return }
                self.outlineView.reloadItem(node, reloadChildren: true)
                self.expandPendingRows()
            }
        }
    }

    static func key(_ url: URL) -> String { url.standardizedFileURL.path }

    /// `fresh`, with each node of `old` that is still there (same name, same
    /// kind) put back in its place along with what was listed under it.
    static func merge(_ old: [FileTreeNode], _ fresh: [FileTreeNode]) -> [FileTreeNode] {
        func id(_ node: FileTreeNode) -> String {
            node.url.lastPathComponent + (node.isDirectory ? "/" : "")
        }
        var kept: [String: FileTreeNode] = [:]
        for node in old { kept[id(node)] = node }
        return fresh.map { kept[id($0)] ?? $0 }
    }

    /// Each listed folder under `nodes` given its fresh listing, depth first.
    static func mergeListed(_ nodes: [FileTreeNode], _ listings: [String: [FileTreeNode]]) {
        for node in nodes where node.isDirectory {
            guard let children = node.children else { continue }
            if let fresh = listings[key(node.url)] {
                node.children = merge(children, fresh)
            }
            mergeListed(node.children ?? [], listings)
        }
    }

    /// Every folder under `nodes` that has been listed, depth first.
    static func forEachListed(_ nodes: [FileTreeNode], _ body: (FileTreeNode) -> Void) {
        for node in nodes where node.isDirectory {
            guard let children = node.children else { continue }
            body(node)
            forEachListed(children, body)
        }
    }

    // MARK: - Expansion state (persisted per worktree)

    /// Absolute paths of all currently-expanded directories.
    func currentExpandedPaths() -> Set<String> {
        var set = Set<String>()
        for row in 0..<outlineView.numberOfRows {
            if let node = outlineView.item(atRow: row) as? FileTreeNode,
               node.isDirectory, outlineView.isItemExpanded(node) {
                set.insert(node.url.standardizedFileURL.path)
            }
        }
        return set
    }

    /// Re-expand directories whose paths are in `paths`. A folder already listed
    /// shows its rows at once, so folders nested in it open in the same pass;
    /// one not listed yet opens as its listing lands (`load`), and so do the
    /// folders under it. Paths not in the tree (hidden since, deleted) wait,
    /// harmlessly, until the root changes.
    func restoreExpansion(_ paths: Set<String>) {
        pendingExpansion.formUnion(paths)
        expandPendingRows()
    }

    /// Opens every row waiting in `pendingExpansion`, top to bottom. Rows a
    /// folder reveals come after it, so one forward pass reaches them.
    private func expandPendingRows() {
        guard !pendingExpansion.isEmpty else { return }
        var row = 0
        while row < outlineView.numberOfRows {
            if let node = outlineView.item(atRow: row) as? FileTreeNode, node.isDirectory {
                let path = Self.key(node.url)
                if pendingExpansion.contains(path) {
                    if !outlineView.isItemExpanded(node) { outlineView.expandItem(node) }
                    if outlineView.isItemExpanded(node) { pendingExpansion.remove(path) }
                }
            }
            row += 1
        }
    }

    // MARK: - Listing

    /// One directory's rows: seahelm-core's `fs.dir` when it answers, the disk
    /// here otherwise (`childNodes`). Blocking; never call on main.
    static func listChildren(of directory: URL, showHidden: Bool = false) -> [FileTreeNode] {
        guard let entries = CoreGit.dir(path: directory.path, showHidden: showHidden) else {
            return childNodes(of: directory, showHidden: showHidden)
        }
        return ordered(entries.map {
            FileTreeNode(url: directory.appendingPathComponent($0.name), isDirectory: $0.isDirectory)
        })
    }

    /// Directories first, each group in Finder's order.
    static func ordered(_ nodes: [FileTreeNode]) -> [FileTreeNode] {
        let byName: (FileTreeNode, FileTreeNode) -> Bool = {
            $0.url.lastPathComponent.localizedStandardCompare($1.url.lastPathComponent) == .orderedAscending
        }
        return nodes.filter(\.isDirectory).sorted(by: byName) + nodes.filter { !$0.isDirectory }.sorted(by: byName)
    }

    /// Lists the contents of `directory` off the disk, with directories first and each group
    /// sorted alphabetically by lastPathComponent. Dotfiles hidden unless `showHidden`.
    static func childNodes(of directory: URL, showHidden: Bool = false) -> [FileTreeNode] {
        let fm = FileManager.default
        guard let items = try? fm.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.isDirectoryKey],
            options: []
        ) else { return [] }

        var nodes: [FileTreeNode] = []
        for item in items {
            let name = item.lastPathComponent
            if !showHidden, name.hasPrefix(".") { continue }
            let isDir = (try? item.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            nodes.append(FileTreeNode(url: item, isDirectory: isDir))
        }
        return ordered(nodes)
    }

    // MARK: - NSOutlineViewDataSource

    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
        if item == nil {
            return rootNodes.count
        }
        guard let node = item as? FileTreeNode, node.isDirectory else { return 0 }
        guard let children = node.children else {
            // Browse mode: not listed yet — list it off the main thread; its rows
            // go in when that lands. Filter mode already materialised children.
            load(node)
            return 0
        }
        return children.count
    }

    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
        if item == nil {
            return rootNodes[index]
        }
        // Only asked for once `numberOfChildrenOfItem` counted listed rows.
        return (item as! FileTreeNode).children![index]
    }

    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool {
        (item as? FileTreeNode)?.isDirectory ?? false
    }

    // MARK: - NSOutlineViewDelegate

    func outlineView(_ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any) -> NSView? {
        guard let node = item as? FileTreeNode else { return nil }
        let id = NSUserInterfaceItemIdentifier("FileCell")
        let cellView: NSTableCellView
        if let reused = outlineView.makeView(withIdentifier: id, owner: self) as? NSTableCellView {
            cellView = reused
        } else {
            cellView = NSTableCellView()
            cellView.identifier = id

            let imageView = NSImageView()
            imageView.translatesAutoresizingMaskIntoConstraints = false
            imageView.imageScaling = .scaleProportionallyDown
            cellView.addSubview(imageView)
            cellView.imageView = imageView

            let textField = NSTextField(labelWithString: "")
            textField.font = AppFont.mono(size: 12)
            textField.translatesAutoresizingMaskIntoConstraints = false
            cellView.addSubview(textField)
            cellView.textField = textField

            NSLayoutConstraint.activate([
                imageView.leadingAnchor.constraint(equalTo: cellView.leadingAnchor, constant: 2),
                imageView.centerYAnchor.constraint(equalTo: cellView.centerYAnchor),
                imageView.widthAnchor.constraint(equalToConstant: 14),
                imageView.heightAnchor.constraint(equalToConstant: 14),
                textField.leadingAnchor.constraint(equalTo: imageView.trailingAnchor, constant: 4),
                textField.trailingAnchor.constraint(equalTo: cellView.trailingAnchor, constant: -2),
                textField.centerYAnchor.constraint(equalTo: cellView.centerYAnchor),
            ])
        }

        let (symbolName, tint) = Self.icon(for: node)
        cellView.imageView?.image = NSImage(systemSymbolName: symbolName, accessibilityDescription: nil)
        cellView.imageView?.contentTintColor = tint
        // Dim dotfiles so hidden items read as secondary.
        let isDotfile = node.url.lastPathComponent.hasPrefix(".")
        cellView.textField?.font = AppFont.mono(size: 12)
        cellView.textField?.textColor = isDotfile ? SemanticColors.muted : SemanticColors.text
        cellView.textField?.stringValue = node.url.lastPathComponent
        return cellView
    }

    // MARK: - Icons

    /// SF Symbol + tint for a node, chosen by directory / file extension so
    /// different file types are visually distinct.
    static func icon(for node: FileTreeNode) -> (String, NSColor) {
        if node.isDirectory { return ("folder.fill", .systemBlue) }

        let name = node.url.lastPathComponent.lowercased()
        switch name {
        case "dockerfile": return ("shippingbox.fill", .systemBlue)
        case "makefile": return ("hammer.fill", .systemGray)
        case "package.swift": return ("shippingbox.fill", .systemOrange)
        case ".gitignore", ".gitattributes": return ("arrow.triangle.branch", .systemOrange)
        default: break
        }
        if name.hasPrefix("readme") { return ("book.fill", .systemGray) }

        switch node.url.pathExtension.lowercased() {
        case "swift": return ("swift", .systemOrange)
        case "json", "yaml", "yml", "toml", "plist", "ini", "conf", "env":
            return ("curlybraces", .systemPurple)
        case "md", "markdown", "txt", "rtf", "log":
            return ("doc.text.fill", .systemGray)
        case "js", "jsx", "ts", "tsx", "py", "rb", "go", "rs", "c", "h",
             "cpp", "cc", "hpp", "m", "mm", "java", "kt", "sh", "bash", "zsh",
             "php", "lua", "dart", "scala", "pl":
            return ("chevron.left.forwardslash.chevron.right", .systemGreen)
        case "html", "htm", "xml", "vue", "svelte":
            return ("chevron.left.forwardslash.chevron.right", .systemOrange)
        case "css", "scss", "sass", "less":
            return ("paintbrush.fill", .systemPink)
        case "png", "jpg", "jpeg", "gif", "svg", "webp", "heic", "bmp", "tiff", "ico":
            return ("photo.fill", .systemTeal)
        case "pdf": return ("doc.richtext.fill", .systemRed)
        case "zip", "tar", "gz", "tgz", "bz2", "7z", "rar":
            return ("doc.zipper", .systemBrown)
        case "mp3", "wav", "aac", "flac", "m4a", "ogg":
            return ("music.note", .systemPink)
        case "mp4", "mov", "avi", "mkv", "webm":
            return ("film.fill", .systemIndigo)
        case "lock": return ("lock.fill", .systemGray)
        case "ttf", "otf", "woff", "woff2": return ("textformat", .systemGray)
        default: return ("doc", .secondaryLabelColor)
        }
    }

    // MARK: - Activation (click / Return)

    func outlineViewSelectionDidChange(_ notification: Notification) {}

    /// Single click or Return: open files, toggle folders.
    @objc func handleActivate() {
        let row = outlineView.clickedRow >= 0 ? outlineView.clickedRow : outlineView.selectedRow
        activateRow(row)
    }

    private func activateRow(_ row: Int) {
        guard row >= 0, let node = outlineView.item(atRow: row) as? FileTreeNode else { return }
        if node.isDirectory {
            animateExpandCollapse {
                if outlineView.isItemExpanded(node) {
                    outlineView.collapseItem(node)
                } else {
                    outlineView.expandItem(node)
                }
            }
        } else {
            onSelectFile?(node.url.path)
        }
    }

    /// Wrap a single user-initiated expand/collapse in an animation context so
    /// child rows slide in/out instead of snapping. Honors "Reduce Motion".
    private func animateExpandCollapse(_ operation: () -> Void) {
        if NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
            operation()
            return
        }
        NSAnimationContext.runAnimationGroup({ context in
            context.duration = 0.2
            context.allowsImplicitAnimation = true
            operation()
        }, completionHandler: nil)
    }

    /// Handle keys not covered by NSOutlineView's built-in arrow navigation.
    /// Returns true if consumed.
    func handleKeyDown(_ event: NSEvent) -> Bool {
        let row = outlineView.selectedRow
        switch event.keyCode {
        case 36, 76: // Return / keypad Enter → open file or toggle folder
            activateRow(row)
            return true
        case 51, 117: // Cmd+Delete → move to trash
            guard event.modifierFlags.contains(.command),
                  row >= 0, outlineView.item(atRow: row) is FileTreeNode else { return false }
            trashSelectedRow(row)
            return true
        default:
            return false
        }
    }

    private func trashSelectedRow(_ row: Int) {
        guard let node = outlineView.item(atRow: row) as? FileTreeNode else { return }
        trash(node)
    }

    private func trash(_ node: FileTreeNode) {
        let url = node.url
        performWrite(
            refreshing: url.deletingLastPathComponent(),
            core: { CoreGit.trash(path: url.path) },
            local: {
                try FileManager.default.trashItem(at: url, resultingItemURL: nil)
                return nil
            })
    }

    // MARK: - Writes

    /// A write, done by seahelm-core when it can (so a worktree elsewhere works
    /// alike) and here when the core cannot, off the main thread; then `dir`
    /// is listed again and opened, and `done` gets the path made.
    private func performWrite(
        refreshing dir: URL,
        core: @escaping () -> CoreGit.WriteOutcome,
        local: @escaping () throws -> String?,
        done: ((String?) -> Void)? = nil
    ) {
        writeQueue.async { [weak self] in
            let outcome: Result<String?, Error>
            switch core() {
            case .done(let path): outcome = .success(path)
            case .refused(let message): outcome = .failure(FileTreeWriteError(message: message))
            case .unavailable: outcome = Result { try local() }
            }
            DispatchQueue.main.async {
                guard let self else { return }
                switch outcome {
                case .success(let path):
                    self.refreshDirectory(dir)
                    done?(path)
                case .failure(let error):
                    self.presentError(error.localizedDescription)
                }
            }
        }
    }

    // MARK: - Context menu

    /// The node the menu currently targets, or nil for the root (empty-area click).
    private func contextNode() -> FileTreeNode? {
        let row = outlineView.clickedRow
        guard row >= 0 else { return nil }
        return outlineView.item(atRow: row) as? FileTreeNode
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        let node = contextNode()

        // The directory new items are created in: the clicked dir, the clicked
        // file's parent, or the tree root.
        menu.addItem(makeItem("New File", #selector(newFileAction)))
        menu.addItem(makeItem("New Canvas", #selector(newCanvasAction)))
        menu.addItem(makeItem("New Folder", #selector(newFolderAction)))

        if node != nil {
            menu.addItem(.separator())
            menu.addItem(makeItem("Rename", #selector(renameAction)))
            menu.addItem(makeItem("Duplicate", #selector(duplicateAction)))
            menu.addItem(makeItem("Move to Trash", #selector(trashAction)))
            menu.addItem(.separator())
            menu.addItem(makeItem("Reveal in Finder", #selector(revealAction)))
            menu.addItem(makeItem("Copy Path", #selector(copyPathAction)))
            menu.addItem(makeItem("Copy Relative Path", #selector(copyRelativePathAction)))
        }

        menu.addItem(.separator())
        let hiddenItem = makeItem(showHidden ? "Hide Hidden Files" : "Show Hidden Files", #selector(toggleHiddenAction))
        menu.addItem(hiddenItem)
        menu.addItem(makeItem("Refresh", #selector(refreshAction)))
    }

    private func makeItem(_ title: String, _ action: Selector) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        return item
    }

    /// Directory that new entries should be created in for the current context.
    private func targetDirectoryURL() -> URL? {
        if let node = contextNode() {
            return node.isDirectory ? node.url : node.url.deletingLastPathComponent()
        }
        return rootPath.map { URL(fileURLWithPath: $0) }
    }

    @objc private func newFileAction() {
        guard let dir = targetDirectoryURL() else { return }
        guard let name = promptForName(title: "New File", placeholder: "untitled.txt") else { return }
        let dest = dir.appendingPathComponent(name)
        performWrite(
            refreshing: dir,
            core: { CoreGit.createFile(path: dest.path) },
            local: {
                guard !FileManager.default.fileExists(atPath: dest.path) else {
                    throw FileTreeWriteError(message: "“\(name)” already exists.")
                }
                try Data().write(to: dest)
                return dest.path
            })
    }

    /// An empty `.excalidraw` file, opened in the Browser as a canvas.
    @objc private func newCanvasAction() {
        guard let dir = targetDirectoryURL() else { return }
        guard var name = promptForName(title: "New Canvas", placeholder: "untitled.excalidraw") else { return }
        if !CanvasFile.isCanvas(name) { name += ".excalidraw" }
        let dest = dir.appendingPathComponent(name)
        performWrite(
            refreshing: dir,
            core: { CoreGit.createFile(path: dest.path, text: CanvasFile.emptyScene) },
            local: {
                guard !FileManager.default.fileExists(atPath: dest.path) else {
                    throw FileTreeWriteError(message: "“\(name)” already exists.")
                }
                try CanvasFile.emptyScene.write(to: dest, atomically: true, encoding: .utf8)
                return dest.path
            },
            done: { [weak self] _ in self?.onSelectFile?(dest.path) })
    }

    @objc private func newFolderAction() {
        guard let dir = targetDirectoryURL() else { return }
        guard let name = promptForName(title: "New Folder", placeholder: "untitled folder") else { return }
        let dest = dir.appendingPathComponent(name)
        performWrite(
            refreshing: dir,
            core: { CoreGit.createDirectory(path: dest.path) },
            local: {
                try FileManager.default.createDirectory(at: dest, withIntermediateDirectories: false)
                return dest.path
            })
    }

    @objc private func renameAction() {
        guard let node = contextNode() else { return }
        let current = node.url.lastPathComponent
        guard let name = promptForName(title: "Rename", placeholder: current, initial: current),
              name != current else { return }
        let source = node.url
        let dest = source.deletingLastPathComponent().appendingPathComponent(name)
        performWrite(
            refreshing: source.deletingLastPathComponent(),
            core: { CoreGit.rename(from: source.path, to: dest.path) },
            local: {
                try FileManager.default.moveItem(at: source, to: dest)
                return dest.path
            })
    }

    @objc private func duplicateAction() {
        guard let node = contextNode() else { return }
        let source = node.url
        performWrite(
            refreshing: source.deletingLastPathComponent(),
            core: { CoreGit.duplicate(path: source.path) },
            local: {
                let dest = Self.uniqueCopyURL(for: source)
                try FileManager.default.copyItem(at: source, to: dest)
                return dest.path
            })
    }

    @objc private func trashAction() {
        guard let node = contextNode() else { return }
        trash(node)
    }

    @objc private func revealAction() {
        guard let node = contextNode() else { return }
        NSWorkspace.shared.activateFileViewerSelecting([node.url])
    }

    @objc private func copyPathAction() {
        guard let node = contextNode() else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(node.url.path, forType: .string)
    }

    @objc private func copyRelativePathAction() {
        guard let node = contextNode() else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(Self.relativePath(of: node.url, from: rootPath), forType: .string)
    }

    /// Path of `url` relative to the worktree `root` (no leading slash). Falls
    /// back to the last path component when `url` is outside `root`.
    static func relativePath(of url: URL, from root: String?) -> String {
        guard let root else { return url.lastPathComponent }
        let rootPath = URL(fileURLWithPath: root).standardizedFileURL.path
        let full = url.standardizedFileURL.path
        if full == rootPath { return "." }
        let prefix = rootPath.hasSuffix("/") ? rootPath : rootPath + "/"
        if full.hasPrefix(prefix) { return String(full.dropFirst(prefix.count)) }
        return url.lastPathComponent
    }

    @objc private func toggleHiddenAction() {
        showHidden.toggle()
    }

    @objc private func refreshAction() {
        // Everything listed so far is listed again; open folders stay open.
        rebuildPathIndex()
        refreshListed()
    }

    // MARK: - Refresh helpers

    /// After a write in `dir`: what is listed is listed again, and `dir` is
    /// opened so the change shows.
    private func refreshDirectory(_ dir: URL) {
        refreshListed(thenExpand: dir)
    }

    private func findNode(for url: URL, in nodes: [FileTreeNode]? = nil) -> FileTreeNode? {
        let target = url.standardizedFileURL.path
        let list = nodes ?? rootNodes
        for node in list {
            if node.url.standardizedFileURL.path == target { return node }
            if let kids = node.children, let found = findNode(for: url, in: kids) {
                return found
            }
        }
        return nil
    }

    private static func uniqueCopyURL(for url: URL) -> URL {
        let dir = url.deletingLastPathComponent()
        let ext = url.pathExtension
        let base = url.deletingPathExtension().lastPathComponent
        var index = 2
        var candidate = dir.appendingPathComponent(ext.isEmpty ? "\(base) copy" : "\(base) copy.\(ext)")
        while FileManager.default.fileExists(atPath: candidate.path) {
            candidate = dir.appendingPathComponent(ext.isEmpty ? "\(base) copy \(index)" : "\(base) copy \(index).\(ext)")
            index += 1
        }
        return candidate
    }

    // MARK: - Prompts

    private func promptForName(title: String, placeholder: String, initial: String? = nil) -> String? {
        let alert = NSAlert()
        alert.messageText = title
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: "Cancel")

        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 240, height: 24))
        field.placeholderString = placeholder
        field.stringValue = initial ?? ""
        alert.accessoryView = field
        alert.window.initialFirstResponder = field

        let response = alert.runModal()
        guard response == .alertFirstButtonReturn else { return nil }
        let value = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }

    private func presentError(_ message: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Operation failed"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}

/// A write the Files tree refused or the filesystem refused, for the alert.
struct FileTreeWriteError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

// MARK: - FileOutlineView

/// Outline view that forwards key presses to the controller (Return, Cmd+Delete)
/// while preserving NSOutlineView's built-in arrow-key navigation.
final class FileOutlineView: NSOutlineView {
    /// Return true to consume the event; false to fall through to default handling.
    var onKeyDown: ((NSEvent) -> Bool)?

    override func keyDown(with event: NSEvent) {
        if onKeyDown?(event) == true { return }
        super.keyDown(with: event)
    }
}
