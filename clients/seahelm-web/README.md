# seahelm-web — Host Gateway browser client

The browser client for Seahelm (plain static page + xterm.js). **In production it talks to seahelm-gateway over WSS** — a standalone service that is a pure client of seahelm-core (wire protocol: `docs/seahelm-gateway-plan.md`, "Web wire protocol").
Once paired it connects straight to `wss://…/ws` and speaks JSON-RPC request/reply plus VT notifies; terminal bytes no longer travel over MQTT.

> **Not an Artifact**: a Claude Artifact's CSP forbids connecting to an external WS, so this has to be opened as an ordinary static page in a browser.

## Production use (Gateway-first)

1. Enable the Host Gateway on the Mac (Seahelm Settings → Host Gateway / Browser access).
2. Open the Gateway page in a browser (e.g. `http://<Mac Tailscale IP>:2783/`, or localhost) — **http or https, either works**.
3. Type the **pairing code** shown in Settings → Pair and connect. The code does not expire; it defaults to 8 random digits, and **Set code…** in Settings lets you choose your own 8–16 digit one.
4. On connect the page runs `session.snapshot` → First Mate paints the pane list → tap a row to open it.
5. The browser remembers the token and reconnects by itself next time. Refreshing the pairing code does not evict a browser that is already paired; **Revoke all remotes** does.

### Text mode (the phone default)

A narrow screen (≤760px) opens on the **Timeline** (MessageStream) and never calls `pane.vt_open`:

- the server pushes `pane.message` (user / tool / assistant / status / decision / notice), replaying each pane's last 80 on connect
- First Mate's timeline also reads `card` rows from its MessageStream: each card stays at its first row, later rows update its resolved state, and waiting buttons come from the current `cards` feed
- the First Mate `Pending N` / `待办 N` toggle filters to waiting cards and suggestions; hidden message runs and older suggestions expand in place
- scrolling up loads earlier messages (`message.history`, paged by `before_seq`, 50 at a time)
- the timeline is stored at `~/.config/seahelm/message-stream/<pane_session_key>.jsonl`, about 2000 rows kept per pane; it survives an app restart and is deleted when the pane closes
- assistant replies render as markdown (`markdown.js` — escape first, then format; only http/https links are allowed through)
- a file the agent names — a path in a code span (`src/a.rs:12`), a markdown link to a path, a bare path with a slash and an extension — is a link that opens a preview sheet (`file-preview.js`): code and text with line numbers and the named line marked, markdown rendered, CSV and TSV displayed as paginated tables with the first row as headers and a Source toggle, images, multi-page PDFs (rendered onto canvases with lazy-loaded PDF.js so mobile and embedded WebKit views scroll past page 1) and MP4 video shown. Read-only `fs.preview.read` accepts absolute file paths outside worktrees through user-facing Seahelm clients; agent-facing `fs.read` remains scoped to worktrees and system temporary folders. All previews are capped at 100 MiB. Media and text files larger than 256 KiB stream in 256 KiB chunks. Relative paths still resolve against the pane's worktree
- the head bar toggles **Timeline / Terminal**; only Terminal takes the VT path
- in timeline mode the terminal key bar folds away and only **Interrupt** is left: Esc for an agent, Ctrl+C for a shell task
- the composer at the bottom sends `pane.send_text`; what is typed (and attached) but not sent is that pane's draft, put away when another pane is selected and back when it returns (in memory, not across a reload)
- the choice is per pane, kept in `localStorage seahelm_surface_modes_v2` (pane key → `text` / `vt`, the latest 200); a pane never chosen for opens on the timeline on every screen. Only the user's own choice is kept: the switch, a shell pane's "Open terminal", or tapping into a mirrored pane's terminal; focus moving by itself (a pane closed, the layout remounted) chooses nothing

A wide window still defaults to VT and can be switched to the timeline by hand. Design: `docs/superpowers/specs/2026-09-17-message-stream-design.md`.

Transport: `/ws` on the page's own origin — the WebSocket the Host Gateway serves.

Gateway handshake:

1. first visit: `auth` → `{code}` → returns `{ok, mac_id, token, vt_binary, vt_deflate, panes}`
2. return visit: `auth` → `{mac_id, token}` (from localStorage); every successful paired auth returns a `token`, and the page stores whichever comes back (a share sign-in never replaces the stored pairing)
3. the auth reply's `panes` fill the list; then a `cards` notify, the `pane.message` replay and `autopilot.state` follow
4. pick a pane → `pane.vt_open`; the server pushes binary VT frames (or legacy JSON)
5. keystrokes → `pane.send_keys` `{pane_session_key, b64}`

Fleet notifies: `pane.status`, `pane.added` (a Pane row), `pane.closed`. The pane menu's **New pane** calls `pane.new {pane_session_key}` and **Close pane** `pane.close {pane_session_key}`; the page re-reads `session.snapshot` after either. There is no split tree on the wire: a worktree's panes are stacked.

### Decisions (core cards)

Everything waiting on the user is a seahelm-core card. The gateway sends `cards {cards: [Card]}` with the **full** current list after auth and on every change, and the page rebuilds its decision state from it (`card-model.js`):

- `question` / `choice` → the question card above that pane's composer; `suggestion` → the "What next?" card under its pane and, among the three newest, in First Mate's timeline.
- First Mate's timeline merges `card` rows by `card_id` with its conversation. The row's first position and source are kept; the latest row supplies the state, while current buttons come from the live feed.
- `approval` / `proposal` / `report` remain keyed by card id (they may have no pane). The ⎈ count and the timeline's `Pending N` / `待办 N` count exclude suggestions.
- tapping label *i* → `cards.answer {id, index: i}`; Skip → `cards.dismiss {id}`. For a multi-select question the labels are the options with ☑/☐ ticks then "✔ Done": an option toggles, Done (index `options.length`) answers. The next `cards` notify is the truth.
- danger styling is computed here: `/(delete|remove|rm -rf|drop|force|reset --hard|overwrite|revoke)/i` on the message, for question / choice / approval.

Wire format:

```
request:  {"id","method","params"}
reply:    {"id","result"} or {"id","error"}
push:     {"type":"notify","method","params"}
```

## Layout of the source

| File | What it does |
|---|---|
| `index.html` | the client itself: First Mate, the worktree detail (timeline / terminal), the developer message log |
| `xterm.js` / `xterm.css` | vendored xterm.js 5.5.0 |
| `xterm-addon-webgl.js` | vendored WebGL renderer — loaded on first terminal open, not at page load; not used on iOS / iPadOS, where its canvas came up empty but for the cursor (DOM rendering there). `?webgl=1` / `?webgl=0` force it on or off, kept in `localStorage seahelm_webgl`; `?webgl=auto` clears that |
| `touch-scroll.js` | vertical touch drag → terminal wheel, so a phone can scroll back |
| `vt-frame.js` | binary VT frame codec, shared by `index.html` and `bench.html`, format matching `HostGatewayVTFrame.swift` |
| `vt-apply.js` | serializes VT frame writes; waits for `term.write` before applying the next frame |
| `term-focus.js` | a click on the chrome does not steal the terminal caret — real input fields excepted |
| `composer-keys.js` | what Enter / Esc mean in the timeline composer; hands both back to an IME while it is composing |
| `timeline-scroll.js` | the timeline sticks to the bottom while you are at it and holds your row when you are not — a rebuild replaces every row, so the place has to be taken and put back by hand |
| `timeline-patch.js` | plans the smallest DOM change from the timeline on screen to the next one: a new message appends, a growing run of calls or the `live` line rewrites the tail, and only a different pane or history paged in above rebuilds |
| `card-model.js` | the core's card list → one decision per pane plus First Mate's cards, danger, multi-select ticks |
| `card-timeline.js` | card-row merging, First Mate decision deduplication, waiting-only suggestion cap, waiting filter, and collapsed message runs |
| `page-card.js` | a page card's frame: the agent's HTML as `srcdoc` behind a no-network CSP in a `sandbox="allow-scripts"` frame, the `seahelm.state` / `onState` / `act` / `resize` runtime it runs first, and the host side that posts new state in and lets an action through only right after the user acted in the frame |
| `pane-pick.js` | which pane a worktree opens on, and the words a row uses for its status |
| `composer-action.js` | what the composer's one button means right now — send, stop, or nothing. Typed text always wins, so an agent being busy never refuses the message you just wrote |
| `composer-attach.js` | files attached to the composer — the paperclip, a pasted screenshot, a drop: each is uploaded to the gateway at once (`file.upload`; past 4 MB — a phone's video — in 4 MB pieces by `file.upload_part`, read one at a time and shown as a percentage; kept under `$TMPDIR/seahelm-drops/`, at most 512 MB) and shown as a thumbnail above the field with its ×; on send the paths follow the words. Share pages have no attach |
| `voice-input.js` | the composer's microphone, shown while the gateway offers voice (`voice` in the sign-in reply; Settings ▸ Pairing ▸ Voice input on the Mac) and the page can record (https or localhost only — over plain http the browser gives no microphone): hold to talk and let go (slide away to cancel), or tap to start and tap again (or 2 minutes) to stop; Esc drops it. The sound goes to the Mac as it is recorded (`voice.stream_*`: 16 kHz PCM every half second), the words so far come back as `voice.partial` and show in the field at the caret, and on stopping whisper.cpp writes the whole of it down and those words replace them — never sent on their own, unless the menu's "Send voice on release" is on and the microphone was held. A gateway that does not stream gets the whole clip as WAV by `voice.transcribe`. Share pages have no microphone |
| `schedules.js` | First Mate's scheduled tasks, from the clock in the list's title bar (not on share pages, which the gateway refuses anyway): one sheet with the global list (`schedule.list` every 10 s while open — status, time in words, next and last run with Open, the enable switch, Run now, Edit, Delete on a second tap, a banner with Turn on while First Mate is off) and the add/edit form (research or a project task with its project and agent, every day / weekdays / weekly / monthly / once / cron); strings follow First Mate's language |
| `worktree-removal.js` | a worktree deleted from the list: its row stays put, dimmed, reading "Deleting…" until `worktree.delete` answers, then is kept off the list for at least 15 s and until nothing names it (at most 5 min). The core ends the panes before it answers, and the desktop mirrors its stale panes back into the core on its next sync, so without this the row went, came back, and went again |
| `devbroker/` | dependency-free node unit tests for the modules above, plus the result collector for `bench.html` |

## The interface

Dark and iOS-native on a phone (17px body, 44pt targets, the system font for prose and monospace only for code); the same parts a step smaller on a desktop.

- **First Mate** (the list) — one row per **worktree** in every grouping (Project / Status / Activity, grouped by the Mac's `fleet.groups`). A row says its status in words as well as colour, what runs there (the agent, or "N panes"), and the last message. There is no pane level in the list.
- **The detail** — a slim head (‹ back, the worktree, ⋯) and a **tab per pane** when it has more than one. **Timeline / Terminal** is the first thing in the ⋯ menu, so the head gives its height to the content. The tabs serve both surfaces. A worktree opens on the pane that wants you: waiting on you, then failed, then running, then the one you last looked at (`pane-pick.js`).
- **Timeline** has its own composer; an open question is a card above it with full-width answers.
- **Terminal** has no composer of ours: tap the screen and type, keys go straight to the pane. A bar carries the keys a phone keyboard lacks — keyboard show/hide, esc, tab, ⇧tab, a sticky **ctrl** (applies to the next key), ^C, ^D and the arrows — and sits above the soft keyboard (`visualViewport`).
- **⋯ menus** — the page's (message log, disconnect) and the pane's (Timeline / Terminal, terminal layout, renderer, copy, new pane, close).
- **New work** — the **+** in the list's title bar opens a sheet: prompt, project, agent.
- **First Mate** — the ⎈ beside it (amber with a count when cards wait) opens the conversation and cards in one timeline; the title's waiting toggle narrows it without changing the composer.
- **PRs** — a worktree with a PR shows `#12 ✓ approved` on its row and, as a link to GitHub, in the detail header.
- **Message log** — a developer column, off by default, toggled from the page menu.

### Responsive

| Width | Layout |
|---|---|
| > 1100px | First Mate + detail, log column toggled by hand |
| ≤ 1100px | log column hidden |
| ≤ 760px | two full screens: First Mate, then a worktree; ‹ First Mate (or the system back gesture) returns |

The terminal fits itself to the width, down to a 9px floor, and pans past that; a one-finger vertical drag scrolls back on a phone; **↓ Latest** appears while you are reading back.

### VT subscription mode

**Terminal layout** in the pane's ⋯ menu switches the VT attach policy (`localStorage seahelm_vt_mode`, default **`single`**):

| Mode | Behaviour |
|---|---|
| **Single** (default) | attach only the focused pane — kind to a weak link and a small screen; with several panes you switch with the tabs in the head |
| **Mirror** ("Every pane") | one VT stream per pane, the worktree's panes stacked top to bottom |

A narrow window is forced to single anyway (a mirror preference is ignored when `layoutFitsMirror` is not satisfied).

## Behaviour on a weak link

| Capability | What it does |
|---|---|
| **Static assets** | the Gateway gzips js/css/html; anything with `?v=` is cacheable long-term; HTTP keep-alive fetches several files over one connection |
| **Deferred WebGL** | `xterm-addon-webgl.js` loads after the first terminal opens, not before |
| **Single by default** | see "VT subscription mode" above — only the focused pane is subscribed; mirror is opt-in |
| **Backpressure** | the Mac's VT send queue is bounded; under backlog it drops old `vt.data` and re-snapshots, so the screen may jump briefly |
| **Browser frame drops** | when the decompress/write backlog passes its depth limit, intermediate `vt.data` is dropped |
| **binary keys** | once `auth` negotiates `keys_binary`, keystrokes go as binary frames (no JSON/base64); an older Mac still gets `pane.send_keys` |

## VT terminal

The Mac serves a faithful PTY stream through **`seahelmd attach`**; the browser renders it with xterm.js.
Gateway notifies carry `{b64, cols?, rows?}`, decoded by `handleVT()`.

Commands (Gateway JSON-RPC):

| method | What it does |
|---|---|
| `pane.vt_open` | attach; `vt.snapshot` first, `vt.data` after |
| `pane.vt_size` | `{cols, rows, take_over}` the page's own grid (0×0: back to passive); sent only under ⋯ ▸ Terminal size ▸ This screen (follows where the page is smaller) or Take over (the page's size alone; the desktop pane shows a notice meanwhile) |
| `pane.vt_keepalive` | 20s heartbeat |
| `pane.vt_close` | detach this client |
| `pane.send_keys` | `{b64}` UTF-8 key sequence; can go as binary frames once `keys_binary` is negotiated |

## Tests

No `npm install` needed — run them straight from `clients/seahelm-web`:

```bash
for t in devbroker/*-test.js; do node "$t" || break; done
```

## Related documents

- `docs/superpowers/specs/2026-08-10-web-host-gateway-design.md` — Gateway design
- `docs/remote-clients-design.md` — the MQTT protocol (Watch/ESP32; the web client uses the Gateway in production)
