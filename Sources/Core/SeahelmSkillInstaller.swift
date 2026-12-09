import Foundation

/// Installs the agent skill at ~/.claude/skills/seahelm/SKILL.md so Claude Code
/// agents running inside a seahelm pane auto-discover how to drive the
/// multiplexer via the `seahelm` CLI. The first rule is the SEAHELM_ENV guard:
/// an agent must not touch the CLI unless it is actually inside a seahelm pane.
enum SeahelmSkillInstaller {
    private static let versionMarker = "<!-- seahelm-skill v16 -->"

    static func skillContents() -> String {
        return """
        ---
        name: seahelm
        description: >-
          Drive the seahelm terminal multiplexer from inside a pane — spawn
          sibling panes, run commands, read their output, and wait on a pane's
          agent status. Use when coordinating work across panes, running a task
          in a side pane, or spawning a helper/sub-agent.
        ---
        \(versionMarker)

        # seahelm

        You may be running inside **seahelm**, a terminal multiplexer. The
        `seahelm` CLI lets you drive it: open panes, run commands, read output,
        and wait on state.

        ## Guard — check this FIRST

        Only use `seahelm` commands if the environment variable `SEAHELM_ENV` is
        `1`. If it is not set, you are **not** inside a seahelm-managed pane —
        do not run `seahelm` commands (they would target another user's session
        or fail). Quick check:

        ```sh
        [ "$SEAHELM_ENV" = 1 ] || { echo "not inside seahelm"; }
        ```

        Your own pane is `$SEAHELM_PANE_ID`. Pass it (or another pane id) to the
        commands below; omit the id to target the currently focused pane.

        Listing, reading, typing into and waiting on panes (`pane list|read|run|
        send-text|send-keys|explain`, `wait`, `events`) are answered by
        seahelm-core and work while the Seahelm window is closed. Split, focus,
        zoom, move, fork, close, `exec` and layouts need the app running.

        ## Concepts

        - **pane** — one terminal running a shell, agent, or command. Referenced
          by `$SEAHELM_PANE_ID` (yours) or an id from `seahelm pane list`.
        - **status** — `idle | running | waiting | error | exited`. For waits,
          `done` means finished (idle or exited).

        ## Commands

        ```sh
        seahelm session snapshot                 # JSON: every pane + status
        seahelm pane list                        # JSON: same
        seahelm pane read <pane> [--source visible|recent|detection] [--lines N]
        seahelm pane run <pane> <command...>     # type command + Enter (any program, agent TUIs too)
        seahelm pane exec <pane> [--timeout MS] <command...>
                                                 # run a shell command and wait: prints its output,
                                                 # exits with its exit code (124 = still running)
        seahelm pane send-text <pane> <text...>  # type without Enter
        seahelm pane send-keys <pane> <key...>   # real key presses, see "Keys" below
        seahelm pane split [<pane>] [--direction right|left|down|up] [--no-focus]
                                                 # prints the NEW pane id
        seahelm pane focus <pane>                # give it keyboard focus
        seahelm pane close <pane>                # close it (kills its session)
        seahelm pane move <pane> <worktree-path> # re-file a pane under another worktree
                                                 # (keeps the session and the agent alive)
        seahelm pane fork <pane> [<worktree-path>] # copy the pane's Claude session into a new pane in
                                                 # another worktree (default: where its agent went);
                                                 # the original turn is stopped, its pane stays
        seahelm pane explain <pane>              # JSON: why this pane is in its status (matched rule + evidence)
        seahelm pane zoom [<pane>] [--on|--off]  # tmux-style full-tab zoom (toggles by default)
        seahelm wait output <pane> --match TEXT [--regex] [--source recent] [--timeout MS]
                                                 # exit 0 if seen, 1 on timeout
        seahelm wait agent-status <pane> --status done [--timeout MS]
                                                 # exit 0 when status reached, 1 on timeout
        seahelm events [--pane P] [--type pane.status_changed] [--after SEQ]
                                                 # stream pane events as JSON lines (until killed)
        seahelm layout export                    # JSON: capture the current split layout as a template
        seahelm layout apply <file|->            # rebuild splits from a template (stdin with -)
        seahelm worktree create --repo <path> --task <text> [--agent claudeCode]
                                                 # new worktree + branch with an agent briefed on <text>
        seahelm worktree delete <worktree-path>  # the row's Delete (asks first if work would be lost)
        seahelm telegram send [--file PATH [--photo]] [--chat ID] [text...]
                                                 # message the user on Telegram through seahelm's bot
                                                 # (text from stdin when none is given; a short text
                                                 # rides as the file's caption; only to the default
                                                 # chat or an allowed user, files up to 50 MB)
        seahelm schedule add <name> (--cron 'M H DOM MON DOW' | --at 'YYYY-MM-DD HH:MM') --brief <text> \\
                [--repo <project path> [--agent ID]] [--max-minutes N]
                                                 # when the user wants something done at a time or on a repeat:
                                                 # with --repo an agent starts on <text> in a new worktree of that
                                                 # project; without, a research report. Name: letters, digits, - _.
                                                 # It waits, disabled, until the user enables it on its card: say so.
        seahelm schedule list                    # every schedule, its status, next and last run (JSON)
        seahelm card show <id> --file page.html [--title T] [--state JSON] [--option LABEL]...
                                                 # a page card: your self-contained HTML (no network) shown to the
                                                 # user above this pane's composer; `seahelm.act(name, data)` in it
                                                 # comes back to you as `[seahelm card <id> #n] <name> <data>`
        seahelm card update <id> [--state JSON] [--file page.html]   # push new state (or HTML) to it
        seahelm card wait <id> [--timeout SECS]  # block for the user's next actions on it (JSON; 124 = timed out)
        seahelm card close <id>                  # take it down
        seahelm canvas add <file.excalidraw> --mermaid FILE|- [--open]
                                                 # a diagram from Mermaid, added below what is on the canvas
                                                 # (the file is made if missing; --open shows it)
        seahelm canvas add <file.excalidraw> --elements FILE|- [--open]
                                                 # the same from Excalidraw element skeletons (JSON array)
        seahelm canvas open <file.excalidraw>    # show it in the Browser of the worktree it is in
        seahelm canvas text <file.excalidraw>    # outline: shapes and their words, what each arrow joins
        seahelm canvas png <file.excalidraw> [-o OUT.png] [--scale N] [--dark]
                                                 # draw it as a PNG (prints the path) to look at
        seahelm update [--check]                 # --check: is a newer Seahelm out? Without it: download,
                                                 # install and relaunch the app, then wait for the new
                                                 # version (panes keep running). Only when the user asks.
        ```

        Output contract: `run`/`send-*` print nothing; `read` prints raw text;
        `list`/`snapshot`/`split` print (split prints just the new id); `wait`
        commands signal via exit code (0 = matched, 1 = timed out).

        ## Recipes

        Run a task in a side pane without stealing your cursor, then read it:

        ```sh
        NEW=$(seahelm pane split --no-focus)
        seahelm pane run "$NEW" npm run dev
        seahelm wait output "$NEW" --match "ready" --timeout 60000
        seahelm pane read "$NEW" --lines 40
        ```

        Spawn a second agent and wait for it to finish:

        ```sh
        HELP=$(seahelm pane split --no-focus)
        seahelm pane run "$HELP" claude
        seahelm wait output "$HELP" --match ">" --timeout 30000
        seahelm pane run "$HELP" "review the diff in src/api and list risks"
        seahelm wait agent-status "$HELP" --status done --timeout 600000
        seahelm pane read "$HELP" --lines 80
        ```

        Interrupt a stuck pane:

        ```sh
        seahelm pane send-keys "$PANE" escape
        seahelm pane send-keys "$PANE" ctrl+c
        ```

        ## Running shell commands

        Prefer `pane exec` over `pane run` for a shell command whose result you
        need. It only runs at an empty zsh prompt — never on top of something
        the user is typing, never into a running program — and refuses with a
        reason instead (exit 2). It returns once the command finishes, with the
        exit code from the shell's own report rather than a guess from the
        screen. The output is what the pane shows for that command (stdout and
        stderr as rendered). A timeout stops the waiting, not the command.
        It needs a zsh pane opened by this version of seahelm; use `pane run`
        for anything else, and for typing into an agent.

        ## Canvas

        A canvas is an `.excalidraw` file in the worktree: the user sees and
        edits it in seahelm's Browser (its tab picks up your changes within a
        second, and the user can undo them), and it goes into git like any
        file. Use one when a picture explains better than prose — an
        architecture, a flow, a plan to sketch together — and put it where the
        project keeps docs (or the worktree's top).

        Mermaid is quickest; flowcharts convert into real, editable shapes and
        arrows, sequence and class diagrams partly, other kinds only as a
        picture:

        ```sh
        seahelm canvas add docs/flow.excalidraw --open --mermaid - <<'EOF'
        flowchart LR
          A[Client] -->|HTTPS| B[API] --> C[(Postgres)]
        EOF
        ```

        For a layout of your own, give element skeletons. Each needs `type`
        (`rectangle`, `ellipse`, `diamond`, `text`, `arrow`, `line`), `x`, `y`;
        shapes take `width`, `height` and `label: {text}`; text takes `text`
        and `fontSize`; an arrow takes `width`/`height` (its extent) or `points`
        and joins shapes with `start: {id}` / `end: {id}` (give those shapes an
        `id`) and a `label`. Colours: `strokeColor`, `backgroundColor` (with
        `fillStyle: "solid"`). Whatever you add goes below what is already
        there, so it never covers the user's drawing:

        ```sh
        seahelm canvas add plan.excalidraw --elements - <<'EOF'
        [{"type":"rectangle","id":"a","x":0,"y":0,"width":180,"height":70,"label":{"text":"Now"}},
         {"type":"rectangle","id":"b","x":320,"y":0,"width":180,"height":70,"label":{"text":"Next"}},
         {"type":"arrow","x":180,"y":35,"width":140,"height":0,"start":{"id":"a"},"end":{"id":"b"}}]
        EOF
        ```

        `add` only adds: to change what is there, edit the file's JSON (each
        element's `x`, `y`, `text`…) — the open tab redraws it. To read what the
        user drew, `canvas text` first (cheap); `canvas png` and look at the
        image when it is a sketch, freehand, or layout that matters.

        ## Keys

        `send-keys` presses keys — it does not paste text, so a TUI reads them as
        keystrokes (a menu takes `down down enter`; a pasted digit it ignores).
        A key is a letter, digit or punctuation character (`a`, `3`, `?`, `/`),
        or `enter tab space escape backspace delete insert home end pageup
        pagedown up down left right f1`–`f12`, or a punctuation name (`minus
        equal left-bracket right-bracket semicolon quote backslash comma period
        slash backtick plus`). Join modifiers with `+`: `ctrl+c`, `shift+tab`,
        `alt+left`, `shift+enter` (a newline in Claude Code's input box).

        ## Being seen

        A pane you act on (`pane run/send-text/send-keys/read/options`, `wait`,
        or one you `split` off) shows a pill naming you — your agent and pane
        handle, e.g. "Claude Code #7" — so the user can tell who is typing into
        it; a click on the pill comes back to your pane. Say what you are doing
        with a global `--note` before the group:

        ```sh
        seahelm --note "running the integration tests" pane run "$HELP" make test
        ```

        ## Notes

        - Pane ids from `pane list`/`snapshot` (`pane_id`) are per-session; your
          own stable id is `$SEAHELM_PANE_ID` (shown as `pane_session_key` in the
          snapshot). Either form works as a `<pane>` argument.
        - Re-read ids after closing panes; don't cache a `pane_id` across changes.
        - If you create a worktree and start working in it, your pane stays filed
          under the worktree you came from (its title shows where you went). To
          re-file it, `seahelm pane move "$SEAHELM_PANE_ID" <new-worktree-path>` —
          it keeps your session and everything running in it. The user may fork
          you there instead (`seahelm pane fork`), which stops your current turn.
        """
    }

    @discardableResult
    static func ensureInstalled() -> Bool {
        let dir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".claude/skills/seahelm", isDirectory: true)
        return ensureInstalled(directory: dir)
    }

    @discardableResult
    static func ensureInstalled(directory: URL) -> Bool {
        let fileURL = directory.appendingPathComponent("SKILL.md")
        let desired = skillContents()
        if let existing = try? String(contentsOf: fileURL, encoding: .utf8),
           existing.contains(versionMarker), existing == desired {
            return false
        }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try desired.write(to: fileURL, atomically: true, encoding: .utf8)
            return true
        } catch {
            NSLog("[SeahelmSkillInstaller] Failed to install: \(error)")
            return false
        }
    }
}
