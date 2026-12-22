import Foundation

/// Installs the Seahelm hook bridge + per-agent integrations at launch, filtered
/// by `enabledHookAgents` (empty installs all of them).
enum AgentHookInstaller {
    /// Shared bridge pieces needed whenever any agent hooks are enabled.
    static func installSharedBridge() {
        SeahelmHookInstaller.ensureInstalled()
        SeahelmSuggestInstaller.ensureInstalled()
        SeahelmCliInstaller.ensureInstalled()
    }

    /// One installed component and whether it landed.
    struct InstallStep {
        let name: String
        let detail: String
        let ok: Bool
    }

    /// Install hooks for the given agent manifest ids (`claude`, `codex`, …),
    /// reporting what happened. `install(agents:)` is the fire-and-forget form.
    @discardableResult
    static func install(agents: [String]) -> [InstallStep] {
        guard !agents.isEmpty else { return [] }
        var steps: [InstallStep] = [
            InstallStep(name: "Hook bridge", detail: "~/.local/bin/seahelm-hook",
                        ok: SeahelmHookInstaller.ensureInstalled()),
            InstallStep(name: "Suggestion bridge", detail: "~/.local/bin/seahelm-suggest",
                        ok: SeahelmSuggestInstaller.ensureInstalled()),
            InstallStep(name: "seahelm CLI", detail: "~/.local/bin/seahelm",
                        ok: SeahelmCliInstaller.ensureInstalled()),
        ]
        let set = Set(agents.map { $0.lowercased() })
        if set.contains("claude") {
            steps.append(InstallStep(name: "Claude Code hooks", detail: "~/.claude/settings.json",
                                     ok: ClaudeHooksSetup.ensureHooksConfigured()))
            steps.append(InstallStep(name: "Claude statusline", detail: "~/.claude/settings.json",
                                     ok: ClaudeStatuslineBridgeInstaller.ensureInstalled()))
            steps.append(InstallStep(name: "seahelm skill", detail: "~/.claude/skills/seahelm",
                                     ok: SeahelmSkillInstaller.ensureInstalled()))
        }
        if set.contains("codex") {
            steps.append(InstallStep(name: "Codex hooks", detail: "~/.codex/hooks.json",
                                     ok: CodexHooksSetup.ensureHooksConfigured()))
        }
        if set.contains("cursor") {
            steps.append(InstallStep(name: "Cursor hooks", detail: "~/.cursor/hooks.json",
                                     ok: CursorHooksSetup.ensureHooksConfigured()))
        }
        if set.contains("grok") {
            steps.append(InstallStep(name: "Grok hooks", detail: "~/.grok/hooks/seahelm.json",
                                     ok: GrokHooksSetup.ensureHooksConfigured()))
        }
        if set.contains("opencode") {
            steps.append(InstallStep(name: "OpenCode plugin", detail: "~/.config/opencode/plugin",
                                     ok: OpenCodePluginInstaller.ensureInstalled()))
        }
        if set.contains("pi") {
            steps.append(InstallStep(name: "Pi extension", detail: "~/.pi/agent",
                                     ok: PiExtensionInstaller.ensureInstalled()))
        }
        if set.contains("antigravity") {
            steps.append(InstallStep(name: "Antigravity hooks", detail: "~/.gemini/config/hooks.json",
                                     ok: AntigravityHooksSetup.ensureHooksConfigured()))
        }
        return steps
    }

    /// Every agent the setup wizard could pick when it wrote
    /// `enabled_hook_agents`. The wizard is gone; a list naming all of them
    /// meant "every agent", so it takes agents added since (Antigravity) too.
    static let wizardAgents: Set<String> = ["claude", "codex", "cursor", "opencode", "pi"]

    /// Whether launch installs every agent's hooks: no list, or the
    /// wizard's whole list.
    static func installsEverything(_ enabledHookAgents: [String]) -> Bool {
        enabledHookAgents.isEmpty
            || wizardAgents.isSubset(of: Set(enabledHookAgents.map { $0.lowercased() }))
    }

    /// Launch-time install: use `enabledHookAgents` when it picks some agents,
    /// otherwise the historical “install everything” path.
    static func installForLaunch(config: Config) {
        guard config.webhook.enabled else { return }
        if installsEverything(config.enabledHookAgents) {
            installSharedBridge()
            ClaudeHooksSetup.ensureHooksConfigured()
            ClaudeStatuslineBridgeInstaller.ensureInstalled()
            CodexHooksSetup.ensureHooksConfigured()
            CursorHooksSetup.ensureHooksConfigured()
            GrokHooksSetup.ensureHooksConfigured()
            OpenCodePluginInstaller.ensureInstalled()
            PiExtensionInstaller.ensureInstalled()
            AntigravityHooksSetup.ensureHooksConfigured()
            SeahelmSkillInstaller.ensureInstalled()
        } else {
            install(agents: config.enabledHookAgents)
        }
    }
}
