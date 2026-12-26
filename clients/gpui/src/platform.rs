//! What differs between macOS, Linux and Windows for this client: where the
//! sockets are, how to reach them, the home directory, and the keys a
//! terminal app keeps for itself. The transport is seahelmd's own (a Unix
//! socket, or a named pipe on Windows), so the client and the daemons agree
//! on it by construction.

use std::io;
use std::path::{Path, PathBuf};

pub use seahelmd::platform::Stream;

/// macOS draws the window's controls itself (the traffic lights) inside a
/// transparent titlebar; elsewhere the client draws them.
pub const MAC: bool = cfg!(target_os = "macos");

pub const WINDOWS: bool = cfg!(target_os = "windows");

/// `$HOME`, else `%USERPROFILE%` (Windows sets no HOME).
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `~/.config/seahelm`, the same on every platform (seahelm-core's too).
pub fn config_dir() -> PathBuf {
    home().join(".config").join("seahelm")
}

#[cfg(windows)]
fn user() -> String {
    std::env::var("USERNAME").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "default".into())
}

/// seahelm-gateway's admin socket: `$SEAHELM_GATEWAY_SOCKET`, else what
/// `seahelm-gateway serve` listens on (the gateway's `paths::gateway_socket`).
pub fn gateway_socket() -> PathBuf {
    if let Some(p) = std::env::var_os("SEAHELM_GATEWAY_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    return PathBuf::from(format!(r"\\.\pipe\seahelm-gateway-{}", user()));
    #[cfg(not(windows))]
    config_dir().join("gateway.sock")
}

/// seahelm-core's socket: `$SEAHELM_CORE_SOCKET`, else what `seahelm-core
/// serve` listens on (`seahelm-core`'s `rpc::core_socket`).
pub fn core_socket() -> PathBuf {
    if let Some(p) = std::env::var_os("SEAHELM_CORE_SOCKET") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    return PathBuf::from(format!(r"\\.\pipe\seahelm-core-{}", user()));
    #[cfg(not(windows))]
    config_dir().join("core.sock")
}

/// A companion binary (`seahelmd`, `seahelm-core`): `$<env>`, else the one
/// beside this executable (how a packaged client ships them), else the
/// one cargo built in this checkout, else whatever PATH finds.
/// A command that opens no console window on Windows. The release client has
/// no console (`windows_subsystem = "windows"`), so every console program it
/// runs — seahelm-core, seahelmd, git — would otherwise flash a window of its
/// own. Elsewhere, a plain `Command`.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn tool(name: &str, env: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(env).filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    if let Some(beside) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(&exe))) {
        if beside.exists() {
            return beside;
        }
    }
    // This checkout's own seahelmd/target, not $CARGO_TARGET_DIR: a target
    // dir shared between checkouts holds whichever one built last.
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../seahelmd/target");
    for profile in ["release", "debug"] {
        let built = target.join(profile).join(&exe);
        if built.exists() {
            return built;
        }
    }
    PathBuf::from(exe)
}

pub fn connect(path: &Path) -> io::Result<Stream> {
    Stream::connect(path)
}

/// What a keystroke in the terminal does with the clipboard, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClipboard {
    /// Copy the selection, keeping it selected (Cmd+C on macOS,
    /// Ctrl+Shift+C elsewhere).
    Copy,
    /// Copy the selection and clear it so a follow-up Ctrl+C sends SIGINT
    /// (Ctrl+C on Windows when text is selected; falls through otherwise).
    CopyAndClear,
    /// Paste text from the clipboard (Cmd+V on macOS, Ctrl+Shift+V elsewhere).
    Paste,
    /// Paste text from the clipboard when it holds text, else let the key
    /// reach the terminal (Ctrl+V on Windows, so pasting an image into an
    /// agent still sends Ctrl+V).
    PasteTextOrPass,
}

/// Clipboard shortcut for a terminal keystroke on this platform: Cmd+C/V on
/// macOS, Ctrl+Shift+C/V elsewhere, plus Windows' Ctrl+C (copy when text is
/// selected, else pass SIGINT) and Ctrl+V (paste text when the clipboard has
/// text, else pass Ctrl+V).
pub fn terminal_clipboard(ks: &gpui::Keystroke) -> Option<TerminalClipboard> {
    terminal_clipboard_for(ks, MAC, WINDOWS)
}

fn terminal_clipboard_for(ks: &gpui::Keystroke, mac: bool, windows: bool) -> Option<TerminalClipboard> {
    let m = &ks.modifiers;
    let app = if mac {
        m.platform
    } else {
        m.control && m.shift && !m.alt && !m.platform
    };
    if app {
        if ks.key.eq_ignore_ascii_case("c") {
            return Some(TerminalClipboard::Copy);
        }
        if ks.key.eq_ignore_ascii_case("v") {
            return Some(TerminalClipboard::Paste);
        }
        return None;
    }
    if windows && m.control && !m.shift && !m.alt && !m.platform {
        if ks.key.eq_ignore_ascii_case("c") {
            return Some(TerminalClipboard::CopyAndClear);
        }
        if ks.key.eq_ignore_ascii_case("v") {
            return Some(TerminalClipboard::PasteTextOrPass);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(s).unwrap()
    }

    #[test]
    fn terminal_clipboard_shortcuts_per_platform() {
        // macOS: Cmd+C / Cmd+V only; Ctrl stays the terminal's.
        assert_eq!(terminal_clipboard_for(&ks("cmd-c"), true, false), Some(TerminalClipboard::Copy));
        assert_eq!(terminal_clipboard_for(&ks("cmd-v"), true, false), Some(TerminalClipboard::Paste));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-c"), true, false), None);
        assert_eq!(terminal_clipboard_for(&ks("ctrl-v"), true, false), None);
        assert_eq!(terminal_clipboard_for(&ks("ctrl-shift-c"), true, false), None);

        // Linux: Ctrl+Shift+C / Ctrl+Shift+V only; Ctrl stays the terminal's.
        assert_eq!(terminal_clipboard_for(&ks("ctrl-shift-c"), false, false), Some(TerminalClipboard::Copy));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-shift-v"), false, false), Some(TerminalClipboard::Paste));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-c"), false, false), None);
        assert_eq!(terminal_clipboard_for(&ks("ctrl-v"), false, false), None);

        // Windows: both Ctrl+Shift+C/V and smart Ctrl+C/V.
        assert_eq!(terminal_clipboard_for(&ks("ctrl-shift-c"), false, true), Some(TerminalClipboard::Copy));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-shift-v"), false, true), Some(TerminalClipboard::Paste));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-c"), false, true), Some(TerminalClipboard::CopyAndClear));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-v"), false, true), Some(TerminalClipboard::PasteTextOrPass));
        assert_eq!(terminal_clipboard_for(&ks("ctrl-alt-c"), false, true), None);
        assert_eq!(terminal_clipboard_for(&ks("ctrl-a"), false, true), None);
        assert_eq!(terminal_clipboard_for(&ks("c"), false, true), None);

        // Case-insensitive key matching.
        let mut upper = ks("ctrl-c");
        upper.key = "C".into();
        assert_eq!(terminal_clipboard_for(&upper, false, true), Some(TerminalClipboard::CopyAndClear));
    }
}
