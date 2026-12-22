import Foundation

enum AgentType: String, Codable, CaseIterable {
    // AI Agents
    case claudeCode
    case codex
    case openCode
    case gemini
    case cline
    case goose
    case amp
    case aider
    case cursor
    case grok
    case kiro
    case pi
    case antigravity
    // Shell tasks
    case brew
    case btop
    case top
    case htop
    case docker
    case npm
    case yarn
    case make
    case cargo
    case go
    case python
    case pip
    case shellCommand   // generic fallback for any non-AI command
    case unknown

    var displayName: String {
        switch self {
        case .claudeCode:   return "Claude Code"
        case .codex:        return "Codex"
        case .openCode:     return "OpenCode"
        case .gemini:       return "Gemini"
        case .cline:        return "Cline"
        case .goose:        return "Goose"
        case .amp:          return "Amp"
        case .aider:        return "Aider"
        case .cursor:       return "Cursor"
        case .grok:         return "Grok"
        case .kiro:         return "Kiro"
        case .pi:           return "Pi"
        case .antigravity:  return "Antigravity"
        case .brew:         return "Homebrew"
        case .btop:         return "btop"
        case .top:          return "top"
        case .htop:         return "htop"
        case .docker:       return "Docker"
        case .npm:          return "npm"
        case .yarn:         return "Yarn"
        case .make:         return "Make"
        case .cargo:        return "Cargo"
        case .go:           return "Go"
        case .python:       return "Python"
        case .pip:          return "pip"
        case .shellCommand: return "Shell"
        case .unknown:      return "Unknown"
        }
    }

    /// CLI command that launches this agent, for auto-starting it in a new
    /// worktree terminal. Nil for non-AI / shell types.
    var launchCommand: String? {
        switch self {
        case .claudeCode: return "claude"
        case .codex:      return "codex"
        case .openCode:   return "opencode"
        case .gemini:     return "gemini"
        case .cline:      return "cline"
        case .goose:      return "goose"
        case .amp:        return "amp"
        case .aider:      return "aider"
        // Cursor Agent CLI — not the `cursor` IDE shim. Bare `cursor` errors with
        // "No Cursor IDE installation found" unless the desktop app's CLI is on
        // PATH; the agent entrypoint is `agent` (also linked as `cursor-agent`).
        case .cursor:     return "agent"
        case .grok:       return "grok"
        case .kiro:       return "kiro"
        case .pi:         return "pi"
        case .antigravity: return "agy"
        default:          return nil
        }
    }

    /// Full agent invocation including the task as the agent's initial prompt
    /// (a positional argument, e.g. `claude 'fix the bug'`). Returns nil for
    /// non-AI / shell types (those are not auto-launched). The task is
    /// shell-escaped because the result is interpreted by a POSIX shell.
    /// The guidance that makes an agent end its reply with suggestions is
    /// not on its command line: seahelm-core hands it over as the SessionStart
    /// hook's added context (`seahelm_core_hooks::suggest::GUIDANCE`).
    func launchCommand(withTask task: String) -> String? {
        launchCommand(withTask: task, agentYolo: Config.load().agentYolo)
    }

    /// Testable overload — avoids Config.load() in unit tests.
    func launchCommand(withTask task: String, agentYolo: Bool) -> String? {
        guard var cmd = bareLaunchCommand(agentYolo: agentYolo) else { return nil }
        let trimmed = task.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            if let flag = taskFlag { cmd += " \(flag)" }
            cmd += " \(ShellEscape.singleQuote(trimmed))"
        }
        return cmd
    }

    /// Binary + optional yolo flag only. Used when the command is *typed* into
    /// a PTY (`seahelmd run`): long quoted argv (task text, `--append-system-prompt`)
    /// gets truncated mid-line and leaves the shell waiting on an unclosed
    /// quote. The initial task is injected afterward via
    /// `InitialAgentTaskDelivery`.
    func bareLaunchCommand(agentYolo: Bool = Config.load().agentYolo) -> String? {
        guard var cmd = launchLine else { return nil }
        if agentYolo, let yolo = yoloFlag {
            cmd += " \(yolo)"
        }
        return cmd
    }

    /// Flags every launch carries, whatever the user's settings.
    ///
    /// Codex (0.171+) otherwise hands its turns to one app-server daemon
    /// shared by every Codex on the machine, which runs each turn's hooks
    /// and shell commands with the environment of whichever pane started
    /// it. Hooks then name that pane, never this one, so this pane gets no
    /// timeline, and a `seahelm` call from its agent speaks as another pane.
    /// `--no-daemon` keeps Codex in the pane's own process.
    var launchFlags: [String] {
        self == .codex ? ["--no-daemon"] : []
    }

    /// The flag the opening prompt follows, for agents that do not take it
    /// as a bare positional argument. Antigravity's `agy` reads a bare word
    /// as nothing (its `-p` runs one prompt and exits); `-i` runs it and
    /// stays. seahelm-core's `actions::task_flag` is the same.
    var taskFlag: String? {
        self == .antigravity ? "-i" : nil
    }

    /// The binary and its `launchFlags`, without the yolo flag or a task.
    var launchLine: String? {
        launchCommand.map { ([$0] + launchFlags).joined(separator: " ") }
    }

    /// Skip-permission / YOLO CLI flag for this agent, if known.
    var yoloFlag: String? {
        switch self {
        case .claudeCode:
            return "--dangerously-skip-permissions"
        case .codex:
            return "--dangerously-bypass-approvals-and-sandbox"
        case .cursor:
            return "--yolo"
        case .grok:
            return "--always-approve"
        case .openCode:
            return "--yolo"
        case .antigravity:
            return "--dangerously-skip-permissions"
        default:
            return nil
        }
    }

    /// Short label for compact UI (the picker chip).
    var shortName: String {
        switch self {
        case .claudeCode: return "Claude"
        case .openCode:   return "OpenCode"
        default:          return displayName
        }
    }

    /// Manifest id used to resolve this agent's detection rules from ManifestStore.
    /// Each known AI agent has its own manifest; anything else falls back to the
    /// generic "agent" manifest.
    var manifestId: String {
        switch self {
        case .claudeCode: return "claude"
        case .codex:      return "codex"
        case .openCode:   return "opencode"
        case .gemini:     return "gemini"
        case .cline:      return "cline"
        case .goose:      return "goose"
        case .amp:        return "amp"
        case .aider:      return "aider"
        case .cursor:     return "cursor"
        case .grok:       return "grok"
        case .kiro:       return "kiro"
        case .pi:         return "pi"
        case .antigravity: return "antigravity"
        default:          return "agent"
        }
    }

    /// Reverse of `manifestId` for agents identifiable by process probe (those
    /// whose manifest declares a `process` block). The generic "agent" manifest
    /// has no process block, so the probe never returns it.
    static func fromManifestId(_ id: String?) -> AgentType {
        switch id {
        case "claude":   return .claudeCode
        case "codex":    return .codex
        case "opencode": return .openCode
        case "gemini":   return .gemini
        case "cline":    return .cline
        case "goose":    return .goose
        case "amp":      return .amp
        case "aider":    return .aider
        case "cursor":   return .cursor
        case "grok":     return .grok
        case "kiro":     return .kiro
        case "pi":       return .pi
        case "antigravity": return .antigravity
        default:         return .unknown
        }
    }

    /// Agent identity carried by a hook event's `source`. Sources are manifest ids
    /// (`OpenCodePluginInstaller` sends "opencode", `PiExtensionInstaller` "pi",
    /// the bridge "codex") except Claude, which identifies itself as "claude-code".
    static func fromHookSource(_ source: String) -> AgentType {
        source == "claude-code" ? .claudeCode : fromManifestId(source)
    }

    var isAIAgent: Bool {
        switch self {
        case .claudeCode, .codex, .openCode, .gemini, .cline,
             .goose, .amp, .aider, .cursor, .grok, .kiro, .pi, .antigravity:
            return true
        default:
            return false
        }
    }

    /// Vendor page that explains how to install this agent. Used by the empty
    /// fleet panel so a missing agent opens its install docs in the browser.
    var installURL: URL? {
        switch self {
        case .claudeCode:
            return URL(string: "https://code.claude.com/docs/en/setup")
        case .codex:
            return URL(string: "https://developers.openai.com/codex/cli")
        case .openCode:
            return URL(string: "https://opencode.ai")
        case .gemini:
            return URL(string: "https://geminicli.com/docs/get-started/installation/")
        case .cline:
            return URL(string: "https://docs.cline.bot/getting-started/installing-cline")
        case .goose:
            return URL(string: "https://block.github.io/goose/docs/getting-started/installation/")
        case .amp:
            return URL(string: "https://ampcode.com")
        case .aider:
            return URL(string: "https://aider.chat")
        case .cursor:
            return URL(string: "https://cursor.com/docs/cli/installation")
        case .grok:
            return URL(string: "https://x.ai")
        case .kiro:
            return URL(string: "https://kiro.dev/docs/getting-started/installation/")
        case .pi:
            return URL(string: "https://pi.dev/docs/latest/quickstart")
        case .antigravity:
            return URL(string: "https://antigravity.google/docs/cli/")
        default:
            return nil
        }
    }

    var isShellTask: Bool {
        !isAIAgent && self != .unknown
    }

    /// Short glyph shown before a worktree tab title (cockpit redesign).
    /// AI agents get a sigil (Claude ✻ / Codex ⟡ / others ◆); shell tasks get
    /// a terminal mark; unknown gets none.
    var tabGlyph: String? {
        switch self {
        case .claudeCode: return "✻"
        case .codex:      return "⟡"
        case .openCode:   return "◇"
        case .gemini:     return "✦"
        case .pi:         return "π"
        case .antigravity: return "▲"
        case .unknown:    return nil
        default:          return isAIAgent ? "◆" : "❯"
        }
    }

    // MARK: - AI Agent detection from terminal content

    // Ordered by specificity to avoid false matches (e.g., "opencode" before "code")
    private static let detectionPatterns: [(pattern: String, type: AgentType)] = [
        ("opencode", .openCode),
        // Before "gemini": Antigravity names the Gemini model it runs.
        ("antigravity", .antigravity),
        ("claude", .claudeCode),
        ("codex", .codex),
        ("gemini", .gemini),
        ("cline", .cline),
        ("goose", .goose),
        ("aider", .aider),
        ("grok", .grok),
        ("cursor", .cursor),
        ("kiro", .kiro),
        ("amp ", .amp),
    ]

    /// Detect agent type from lowercased terminal content (for AI agents)
    static func detect(fromLowercased content: String) -> AgentType {
        for (pattern, type) in detectionPatterns {
            if content.contains(pattern) {
                return type
            }
        }
        return .unknown
    }

    // MARK: - Shell command detection from command line

    private static let commandMap: [String: AgentType] = [
        "brew": .brew, "btop": .btop, "top": .top, "htop": .htop,
        "docker": .docker, "npm": .npm, "npx": .npm,
        "yarn": .yarn, "make": .make, "cargo": .cargo, "go": .go,
        "python": .python, "python3": .python,
        "pip": .pip, "pip3": .pip,
    ]

    /// Detect shell task type from a command line string.
    /// Handles full paths (/usr/local/bin/brew) and env prefixes (ENV=val make).
    static func detect(fromCommand command: String) -> AgentType {
        let tokens = command.split(separator: " ", maxSplits: 10)
        guard !tokens.isEmpty else { return .unknown }

        // Skip leading KEY=VALUE environment variable assignments
        for token in tokens {
            let str = String(token)
            if str.contains("=") && !str.hasPrefix("=") {
                continue
            }
            // Extract basename if it's a full path
            let name = (str as NSString).lastPathComponent.lowercased()
            if let type = commandMap[name] {
                return type
            }
            // First non-env token that doesn't match → generic shell
            return .shellCommand
        }
        return .unknown
    }
}
