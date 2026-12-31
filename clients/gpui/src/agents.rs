//! Empty-fleet agent list: every AI agent Seahelm can launch, lit when its
//! binary is on PATH and dimmed otherwise. Click opens the vendor install page
//! (same role as the macOS `EmptyFleetAgentsView`).

use std::collections::HashSet;
#[cfg(not(windows))]
use std::process::Command;

use seahelm_core_types::AgentType;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInfo {
    pub agent: AgentType,
    pub detected: bool,
}

impl AgentInfo {
    pub fn glyph(&self) -> &'static str {
        self.agent.tab_glyph().unwrap_or("◆")
    }

    pub fn install_url(&self) -> Option<&'static str> {
        self.agent.install_url()
    }

    /// Wire identifier expected by `seahelm-core` (`worktree.create` /
    /// `worktree.options`), matching `Agent::raw()` on the daemon side.
    pub fn wire_id(&self) -> &'static str {
        use AgentType::*;
        match self.agent {
            ClaudeCode => "claudeCode",
            Codex => "codex",
            OpenCode => "openCode",
            Gemini => "gemini",
            Cline => "cline",
            Goose => "goose",
            Amp => "amp",
            Aider => "aider",
            Cursor => "cursor",
            Grok => "grok",
            Kiro => "kiro",
            Pi => "pi",
            Antigravity => "antigravity",
            _ => "claudeCode",
        }
    }
}

/// PATH scan of every AI agent, matching the macOS `AgentDetector` set.
pub fn scan() -> Vec<AgentInfo> {
    let bins: Vec<&'static str> = AgentType::ai_agents().iter().filter_map(|a| a.launch_bin()).collect();
    let found = commands_on_path(&bins);
    AgentType::ai_agents()
        .iter()
        .copied()
        .filter_map(|agent| {
            let bin = agent.launch_bin()?;
            Some(AgentInfo {
                agent,
                detected: found.contains(bin),
            })
        })
        .collect()
}

fn commands_on_path(bins: &[&str]) -> HashSet<String> {
    if bins.is_empty() {
        return HashSet::new();
    }
    #[cfg(windows)]
    {
        let mut found = HashSet::new();
        let Some(paths) = std::env::var_os("PATH") else {
            return found;
        };
        let dirs: Vec<std::path::PathBuf> = std::env::split_paths(&paths).collect();
        let exts = windows_pathext(std::env::var_os("PATHEXT").as_deref());
        for bin in bins {
            if windows_bin_in_dirs(bin, &dirs, &exts) {
                found.insert((*bin).to_string());
            }
        }
        found
    }
    #[cfg(not(windows))]
    {
        // Login shell so `~/.local/bin` from zshrc is visible, as the macOS app's
        // `ProcessRunner.commandPaths` does.
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let script = bins
            .iter()
            .map(|b| format!("command -v {b} >/dev/null 2>&1 && printf '%s\\n' {b}"))
            .collect::<Vec<_>>()
            .join("; ");
        let Ok(out) = Command::new(&shell).args(["-lic", &script]).output() else {
            return HashSet::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }
}

#[cfg(any(windows, test))]
fn windows_pathext(raw: Option<&std::ffi::OsStr>) -> Vec<String> {
    let mut exts: Vec<String> = raw
        .and_then(|v| v.to_str())
        .into_iter()
        .flat_map(|s| s.split(';'))
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| if e.starts_with('.') { e.to_ascii_lowercase() } else { format!(".{}", e.to_ascii_lowercase()) })
        .collect();
    for required in [".exe", ".cmd", ".bat", ".com"] {
        if !exts.iter().any(|e| e == required) {
            exts.push(required.to_string());
        }
    }
    exts
}

#[cfg(any(windows, test))]
fn windows_bin_in_dirs(bin: &str, dirs: &[std::path::PathBuf], exts: &[String]) -> bool {
    dirs.iter().any(|d| {
        d.join(bin).is_file() || exts.iter().any(|ext| d.join(format!("{bin}{ext}")).is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ai_agent_has_install_url_and_bin() {
        for agent in AgentType::ai_agents() {
            assert!(agent.launch_bin().is_some(), "{agent:?}");
            let url = agent.install_url().expect("install_url");
            assert!(url.starts_with("https://"), "{agent:?}: {url}");
            let info = AgentInfo { agent: *agent, detected: true };
            assert!(!info.wire_id().is_empty());
        }
    }

    #[test]
    fn windows_path_scan_finds_cmd_and_exe_shims() {
        let dir = std::env::temp_dir().join(format!("gpui-agents-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pi.cmd"), b"@echo off").unwrap();
        std::fs::write(dir.join("agy.exe"), b"").unwrap();
        let exts = windows_pathext(Some(std::ffi::OsStr::new(".COM;.EXE;.BAT;.CMD")));
        assert!(windows_bin_in_dirs("pi", std::slice::from_ref(&dir), &exts));
        assert!(windows_bin_in_dirs("agy", std::slice::from_ref(&dir), &exts));
        assert!(!windows_bin_in_dirs("missing-tool", std::slice::from_ref(&dir), &exts));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
