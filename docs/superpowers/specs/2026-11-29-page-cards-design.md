# Page cards: a card the agent draws

Status: phase 1 built 2026-11-29 (core, CLI, hook delivery, seahelm-web);
phase 3 built 2026-11-29 (island, Telegram's Mini App button);
phase 4 design only. Phase 2's hook delivery went into phase 1: it has no
use without a page to deliver from (see "Return path").

## Why

Every card today is extracted, not authored: a permission dialog read off the
screen, an AskUserQuestion from a hook, a `::seahelm-suggest::` line, First
Mate's approvals. That is the strength of the system — it works without the
agent knowing seahelm, every card fits a Telegram message and the island, and
First Mate can count and learn from it. It is also its ceiling: a choice that
does not fit a row of buttons (two designs side by side, a five-field form, a
screenshot to mark up, ten issues to sort into three buckets) falls back to a
wall of text in the terminal.

A *page card* lets the agent author the card: an HTML page, shown inline in
seahelm-web and in the island, whose actions come back to the agent. It is
the one thing It (itcan.do, formerly Surface) does that seahelm cannot; this
design takes its page model and its hook-based return path, and keeps
seahelm's rules where It has none (who may answer, what a page may reach,
when to interrupt).

Page cards are for what buttons cannot carry. A next step stays a suggest
line; the guidance says so.

## Decisions

- One more `CardKind`, `Page`, in the same queue (`core-registry/src/cards.rs`),
  not a second system.
- **`options` stay required.** They are the card's fallback, drawn wherever a
  page cannot be (GPUI, a plain Telegram message, the terminal's inline
  buttons). A page card is never worse than today's cards.
- **Ownership comes from the kernel**, not a parameter: the core resolves the
  socket peer's pid to its pane (`peer.rs`) and files the card there. A pane
  that goes takes its page cards with it (`Gone`).
- **No network for pages** (decided 2026-11-29). Data comes through `state`;
  pictures and fonts are data URIs or bundle files. A page cannot leak what it
  shows. No CDN libraries; if a need shows up, seahelm may bundle a few
  (`seahelm.lib("chart")`) later.
- **Only a real user gesture acts**, and only the user answers (D14 as for
  every card).
- **macOS renders in the island**, expanded in place (decided 2026-11-29), not
  in the document pane.

## Model

```rust
pub struct PageSpec {
    pub page_id: String,      // the agent's name for it, unique in its pane
    pub title: String,
    pub html: String,         // one document, everything inline, ≤ 512 KB
    pub state: Value,         // what the agent pushes to the page, ≤ 256 KB
    pub rev: u64,             // moves when the HTML does
    pub state_rev: u64,       // moves when the state does
}
// Card gains: pub page: Option<PageSpec>
```

- Key: `worktree#page#pane#page:<page id>` (the payload). `show` with an id
  already up is an update (`upsert`: same options keep the card id).
- A page card is not one-shot. An action does not resolve it; it stays
  pending until the agent closes it, the user dismisses (Skip) it, or its
  pane goes. `Answer` gains `Answer::Action { card, action, data }`; action
  numbers (`seq`, per card) are kept with the queue (`page_actions.rs`).
- Undelivered actions are dropped after 24 h or with their card. (No
  `--waiting` yet: that comes with the suggestion `[waiting]` tag.)

## Agent side

```
seahelm card show   --id <id> --title <t> (--file page.html | --dir d) [--state JSON | --state-file F] [--option LABEL]…
seahelm card update <id> [--state JSON | --state-file F] [--file …] [--title T]
seahelm card wait   <id> [--timeout SECS]  # blocks for the next actions, prints JSON; 124 = timed out
seahelm card close  <id>
```

RPCs on `core.sock`: `cards.page.show|update|close|wait`, plus `cards.page`
`{id}` for clients to fetch the bundle and state. `show` is refused from
outside a pane (no pane to own it) and for bundles over the cap.

Guidance (`suggest::GUIDANCE`, SessionStart): prefer the suggest line; use
`card show` only for comparisons, forms, visual review, sorting — what buttons
cannot carry; an action is not approval to delete, send, merge or pay — ask in
the conversation for those.

## Page runtime and sandbox

The host injects a small runtime ahead of the page:

```js
seahelm.state            // last state pushed
seahelm.onState(fn)
seahelm.act(name, data)  // JSON-serialisable, ≤ 64 KB
seahelm.resize(px)
```

over `postMessage` to the host. Every host loads the page the same way:

- `<iframe sandbox="allow-scripts">` (never `allow-same-origin`), or the
  WKWebView equivalent.
- CSP: `default-src 'none'; script-src 'unsafe-inline'; style-src
  'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'`.
  No `connect-src`, no frames, no forms posting anywhere.
- The host forwards an `act` only if the frame has focus and saw a trusted
  user gesture in the last second (`navigator.userActivation` on the host side
  of the click, or the WKWebView's own event). Actions a page sends by itself
  are dropped, not flagged.
- Forwarded actions go to `cards.answer {id, action, data}`; the core's peer
  check refuses a caller inside an agent's pane, as for every answer.

## Return path

The core is already the one receiver of hooks, so delivery is a hook answer
where it can be, and typing only where it must:

| agent state | delivery |
|---|---|
| mid-turn | next **PostToolUse** answer, `additionalContext` |
| turn ending with actions undelivered | **Stop** answer `{"decision":"block","reason":…}` |
| idle at its prompt | pasted line + Submit, as a suggestion answer: `[card <id> #<seq>] <action> <json>` |

- Claude Code and Codex both take both hook answers. `seahelm-hook` today
  prints only SessionStart's context; it learns to print what the core hands
  back for PostToolUse and Stop. Other agents get the idle path only.
- Data over ~500 bytes is written to `cards/<id>/actions/<seq>.json` and the
  message names the file.
- At-least-once with a per-card `seq`; the agent can drop repeats.
- `card wait` takes actions off the queue before any of the three paths.
- An undelivered action on a pane whose agent is gone stays with the card and
  goes when an agent hooks in again (resume), or expires with it.

Suggestion answers stay typed: the user answers one after the turn has
ended, when there is no hook left to ride. (Measured 2026-11-29 on Codex
0.171: a pasted line plus one Return submits at idle and steers a running
turn, so typing into Codex needs no workaround either.) A blocked Stop is not
recorded as the turn's end: the core answers it and skips the rest of the
hook.

## Clients

- **seahelm-web** (`page-card.js`, wired in `index.html`'s reply bar): a page
  card is the pane's decision (a question outranks it, it outranks a
  suggestion), drawn above the composer with its title, Full screen, Skip and
  the fallback options small underneath. The frame is kept across renders:
  new state is posted in, new HTML reloads it. HTML and state come through
  the gateway (`cards.page`), on the existing pairing; a share page reads
  only its own pane's.
- **macOS island**: a page card's row shows its title and *Open*; Open (or a
  card that pops the island) expands the opened island into the page —
  a WKWebView (`NSViewRepresentable`) in place of the timeline, with a back
  control to the timeline, the composer kept, at the island's width and
  height cap. The HTML is loaded from the core over `cards.page` with
  `loadHTMLString` (the page is one document, so no scheme handler is
  needed), behind the same CSP meta as the web; actions need a real click or
  key press in the view within the last second.
- **Telegram**: every page card goes out as its own message (an agent
  waiting in `card wait` ends no turn, so no notice would carry it), with
  its fallback options. In a private chat a `web_app` button "📄 Open page"
  comes first, opening `telegram.mini_app_url` with `?card=<id>` (Telegram-
  verified sign-in); groups refuse `web_app` buttons, so they get the
  options alone. seahelm-web opened with `?card=` selects that card's pane.
- **GPUI**: no web view: the card strip shows "Page", the fallback options and "Open page ↗", which opens seahelm-web on the card (`?card=<id>`) at the gateway's public URL, else `http://localhost:<port>/`.

## Interruption

- An agent's page card is raised while the user works with it: an answering
  card in the budget's terms, shown at once, uncounted.
- Only `--waiting` counts in `待办 N`, pops the island and reaches Telegram —
  the suggestion rule.
- First Mate may use page cards later (inventory as a checklist table, a
  richer brief); not in this design.

## Phases

1. **Built.** Core `Page` kind, HTML kept in the card (one document, no
   bundle directory); CLI `show|update|close|wait`; seahelm-web in the reply
   bar; delivery by `card wait`, PostToolUse / Stop hooks (Claude Code,
   Codex) and typing at idle.
2. (Folded into 1.)
3. **Island built**: the page in place of the timeline, at the island's
   width (540 pt; widening it is left for later). **Telegram built**: page
   cards go out as their own message; a private chat gets "📄 Open page"
   (`web_app`, `?card=<id>`), which seahelm-web opens on the card's pane.
4. **GPUI built**: "Open page ↗" opens seahelm-web on the card in the
   browser (the gateway's public URL, else its local port). Still to do:
   First Mate pages; page bundles with files; a wider island.

## Not doing

- It's Auto-wake (reopening a closed conversation headless with permissive
  modes). seahelm panes outlive their clients; an agent that is gone gets its
  actions when it is resumed in a pane the user can see.
- Pages as the default for anything the user decides. Buttons stay the
  default.
