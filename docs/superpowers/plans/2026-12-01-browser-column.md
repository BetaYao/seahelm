# Browser column — implementation plan

Decided 2026-12-01 (grilling session, Q1–Q19). macOS app only.

## Target

Three columns: **Fleet | Terminal | Browser**. A toggle at the far right of the
title bar (and ⌘⇧B) shows/hides Browser, globally. Browser holds, per worktree,
tabs of files, diffs, PR review and web pages (WKWebView). While Browser is
shown the Terminal column presents the worktree's panes as tabs; hidden, it is
the spatial split (Flat). The split tree itself never changes between the two.

## What already exists and is reused

| Need | Existing piece |
|---|---|
| Terminal "Tab" mode | Compact's pane tabs: `CompactMode.shouldShowPaneTabs`, `DashboardViewController.finalizePaneLayout` (zoom on the focused leaf + `refreshPaneTabs`), the header-hosted `EditTabStripView` (`TerminalHeaderView.paneStrip`, `HeaderStripMode.terminalOnly`), `MainWindowController.moveFocus` → `cyclePaneTab` |
| File / diff tab content + toolbars | `DocumentPaneView.makeContent` (`CenterOverlayView(embedded:)`, `CodeEditorView`, `DiffReviewView`, `MediaPreviewView`) |
| Tab strip | `EditTabStripView` |
| Column + divider chrome | `WindowChromeController` (sidebar column + `ChromeDividerView`), `ChromeLayoutState`, `Config.sidebarWidth` persistence in `MainWindowController` |
| Link routing hook | `GHOSTTY_ACTION_OPEN_URL` → `TerminalLinkOpener.handle` / `TerminalLinkPolicy.decide` |

## Phases

Status (2026-12-01): phases 1–6 implemented on `feat/browser-column`. The
empty page and blank web tabs list recently opened items, kept in memory until
phase 6 persists them. Phase 4 deviates in two places: Ghostty fires a link only
on a bare ⌘-click (`Surface.zig` matches the link modifier exactly), so ⌥'s swap
lives in the pane's right-click menu as an alternate item, not on ⌘⌥-click; and
a terminal link opens in the selected worktree's Browser rather than the clicked
station's — every pane on screen belongs to that worktree, so no station needs
to travel through `GhosttyBridge`. Phase 5 replaced `PRReviewCoordinator` with
`PRDiffView`: "Preview PR #n" used to open the repository's PR list and ignore
the number; it now opens that PR, with the list one button away. Phase 6 keeps
the tabs in `~/.config/seahelm/browser-tabs.json`, not `Config.browser_tabs`:
three `Config` copies save in this app (the terminal coordinator's on every
split), and a stale one would put old tabs back — the same hazard phase 1's
`browser_visible` / `browser_width` had, fixed now by syncing them into the
other two copies before each save. The active tab is kept by index (a web tab's
id is minted per run), and worktrees are forgotten when their directory is gone,
not when the fleet stops listing them.

Each phase builds, passes tests and is mergeable on its own.

### Phase 1 — Browser column shell + toggle

- `WindowChromeController`: add `browserColumn` (header row with tab strip +
  `+`; content host) trailing the terminal column, a second `ChromeDividerView`
  between them, `browserWidthConstraint`. Min widths: Fleet 240, Terminal 480,
  Browser 360 (`ChromeLayoutMetrics.minBrowserWidth`, `minTerminalWidth`;
  raise `minSidebarWidth` 200 → 240).
- `ChromeLayoutState`: `browserVisible: Bool`, `browserWidth: CGFloat`;
  `toggleBrowser()`.
- `Config`: `browser_visible` (default false), `browser_width` (default 520),
  lenient-decoded, written through `Config.merged` like `sidebar_width`.
- Toggle button: `TerminalHeaderView`, trailing end of the row after the fork
  controls (`chrome.icon.browser`, `sidebar.right` symbol, accent tint when
  shown). Shortcut: `GlobalKeymap` `[.command, .shift]` + `b` → `.toggleBrowser`;
  `MenuBuilder` View ▸ "Toggle Browser" ⇧⌘B.
- Showing Browser when the window is too narrow (Q16): grow the window up to the
  screen's `visibleFrame`; if still short, shrink Terminal to its minimum, then
  Browser. Fleet is never auto-collapsed. Pure function
  `BrowserFit.widths(window:screen:fleet:browser:) -> (windowWidth, terminal, browser)`
  so it is unit-testable.
- Showing via the button / ⌘⇧B does not move keyboard focus (Q18), except to the
  empty page's address bar.
- Tests: `ChromeLayoutStateTests` (toggle), new `BrowserFitTests`,
  `ChromeLayoutMetricsTests` (clamps), `ConfigTests` (round-trip + lenient).

### Phase 2 — Terminal Tab mode follows Browser

- Generalise `CompactMode.shouldShowPaneTabs(compactActive:paneCount:)` to
  `shouldShowPaneTabs(compactActive:browserVisible:paneCount:)`:
  `(compactActive || browserVisible) && paneCount > 1`. `DashboardViewController`
  gets `isBrowserVisible` (set from chrome state, like `setCompactActive`) and
  calls `refreshCompactPresentationIfNeeded()` on change.
- Tab labels (Q10): `#n` (`CoreLink.handles`) + `PaneTitleResolver.title` +
  status dot. Extend `EditTabStripView.Item` with optional `badge` and
  `statusColor`; order is `tree.paneIds` (already leaf order).
- ⌘D / ⌘⇧D keep splitting; the new pane is focused, so `applyZoomToFocusedLeaf`
  already shows it as the active tab. ⌘⌥←/→ cycle tabs (existing
  `moveFocus` path); make ⌘⌥↑/↓ a no-op while in tab mode (today either axis
  cycles). Zoom (`seahelm pane zoom`, menu) refused while in tab mode.
- `syncHoistedStrips` / `applyShareVisibility`: the share button and title hide
  in tab mode as in compact — confirm that is acceptable on a wide window, or
  keep the share button visible when not compact.
- Tests: `CompactModeTests`, a `DashboardViewController` test that toggling
  browser visibility zooms/unzooms without touching `tree.root`.

### Phase 3 — Move documents into Browser; delete `SplitNode.document`

- New `BrowserPaneView` (from `DocumentPaneView`): one per worktree, kept in
  `DashboardViewController.browserPanes[worktreePath]`, swapped into the browser
  column's content host on worktree selection (Q3). Item enum grows:
  `.file`, `.change`, `.pullRequest(repo:, number:)`, `.web(url:)`, `.blank`.
- Last tab closed → `.blank` page, Browser stays shown (Q12). ⌘W: when the
  first responder is inside the browser column, close the active browser tab
  (replaces `closeFocusedDocumentTab`).
- Reuse rules (Q17): same `key` focuses the existing tab (diff re-read); new tabs
  insert right of the active one.
- `openDocument(_:)` → `openInBrowser(_:)`: auto-shows Browser (Q6), focuses the
  new tab's content (Q18). Callers: side panel Files/Changes, terminal Preview
  (`openFile(path:)`).
- Delete: `SplitNode.document`, `SplitTree.insertDocument/removeDocument/
  documentId/documentFocused`, `SplitContainerView.documentView` and its frame /
  focus / wash / drop code, `TerminalCoordinator` document cases,
  `DashboardViewController.documentPanes`. `paneIds` becomes `allLeaves` ids.
  `CodableSplitNode.from` no longer needs to drop anything.
- Tests: port `DocumentPaneTests` → `BrowserPaneTests`; `SplitNodeTests`,
  `SplitContainerLayoutTests`, `SplitContainerDropTests` lose their document
  cases.

### Phase 4 — Web tabs

- `BrowserWebView`: `WKWebView` + address bar, back / forward / reload, title
  from `title` KVO into the tab. One shared persistent
  `WKWebsiteDataStore.default()` for every worktree (Q14). Links clicked inside a
  page navigate in the same tab (Q17); `target=_blank` too.
- Blank page: focused address bar plus "recently opened" (last 10 items across
  this worktree's history).
- Terminal links (Q4): in `TerminalLinkOpener.handle`, after the policy allows
  it, a `http(s)://localhost|127.0.0.1|[::1]` URL goes to
  `openInBrowser(.web)` of the clicked pane's worktree; everything else to
  `NSWorkspace`. Holding ⌥ inverts. Needs the originating station, so pass the
  surface target through from `GhosttyBridge` (today `handle` gets none).
- Tests: `TerminalLinkPolicyTests` gains the routing decision (pure function
  `TerminalLinkRoute.decide(url:, invert:) -> .browser | .system`).

### Phase 5 — PR review into Browser

- `PRReviewCoordinator`: the PR list and a PR's diff open as `.pullRequest`
  browser tabs instead of `showCenterOverlay`. `showCenterOverlay` keeps only
  Settings (Q15); remove its unused file/preview parameters if nothing else
  passes them.

### Phase 6 — Persistence

- `Config.browser_tabs`: `{ worktreePath: { tabs: [item], active: key } }`,
  item = `{kind: file|change|pr|web, path|url|repo+number}`; blank tabs not
  saved. Written on tab change (debounced), restored at launch; content built on
  first activation (Q13). Drop entries for worktrees no longer listed.
- Tests: `ConfigTests` round-trip, lazy-build test on `BrowserPaneView`.

## Docs to update when it lands

- `CLAUDE.md` — UI Layer ▸ Dashboard (document pane → Browser column; three
  columns), Split section (no `.document`), the PR review / `showCenterOverlay`
  note.

## Settled after the grilling

- Compact (window content < 760 pt): the Browser column is not laid out;
  `browser_visible` is kept, and ⇧⌘B / opening content shows Browser as a drawer
  over the terminal from the right, mirroring the Fleet drawer. Leaving compact
  closes the drawer (phase 1 does the drawer; phase 3 opens it on content).
- Tab mode outside compact keeps the header's share button visible (phase 2).
