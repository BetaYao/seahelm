//! Delivering seahelm-core's notices, click-to-focus activation, and the
//! client's own event log.
//!
//! The core decides when a pane's turn deserves a banner (`pane.notice`:
//! fingerprint dedupe, cooldown, the stability gate, whether it was on
//! screen); the client only shows it, with what each platform has without
//! an app bundle: `osascript` on macOS, `notify-send` on Linux, a WinRT
//! toast through PowerShell on Windows.
//!
//! On Windows, clicking a toast launches a registered `seahelm://focus?...`
//! protocol URL, which hands the target worktree/pane to the already-running
//! GPUI window over its local named pipe (`platform::activate_socket`).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Where clicking a notification should jump to in the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusTarget {
    #[serde(default)]
    pub worktree_path: String,
    #[serde(default)]
    pub pane_session_key: String,
}

impl FocusTarget {
    pub fn is_empty(&self) -> bool {
        self.worktree_path.trim().is_empty() && self.pane_session_key.trim().is_empty()
    }
}

/// Extract the focus target from a `pane.notice` event.
pub fn target(notice: &Value) -> FocusTarget {
    let s = |k: &str| notice.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    FocusTarget {
        worktree_path: s("worktree_path"),
        pane_session_key: s("pane_session_key"),
    }
}

/// The banner for a `pane.notice`: the worktree and what happened, then
/// the agent's last words. None when the pane is the one on screen.
pub fn text(notice: &Value) -> Option<(String, String)> {
    if notice.get("is_target_visible").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let s = |k: &str| notice.get(k).and_then(Value::as_str).unwrap_or_default();
    let worktree = Path::new(s("worktree_path")).file_name().and_then(|n| n.to_str()).unwrap_or("Seahelm");
    let what = match s("new_status") {
        "Idle" | "Exited" => "finished",
        "Waiting" | "Blocked" | "NeedsInput" => "needs you",
        "Error" => "hit an error",
        "Running" => "started",
        other => other,
    };
    let title = format!("{worktree} {what}");
    let words = [s("last_assistant_message"), s("last_message")].into_iter().find(|w| !w.trim().is_empty()).unwrap_or("");
    let mut body: String = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if body.chars().count() > 200 {
        body = body.chars().take(199).collect::<String>() + "…";
    }
    Some((title, body))
}

/// Encode a `FocusTarget` as a `seahelm://focus?...` protocol URI.
pub fn focus_url(target: &FocusTarget) -> String {
    let mut params = Vec::new();
    if !target.worktree_path.is_empty() {
        params.push(format!("worktree={}", percent_encode(&target.worktree_path)));
    }
    if !target.pane_session_key.is_empty() {
        params.push(format!("pane={}", percent_encode(&target.pane_session_key)));
    }
    if params.is_empty() {
        "seahelm://focus".into()
    } else {
        format!("seahelm://focus?{}", params.join("&"))
    }
}

/// Parse a `seahelm://focus?...` protocol URI into a `FocusTarget`.
pub fn parse_focus_url(raw: &str) -> Option<FocusTarget> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("seahelm://")
        .or_else(|| {
            let prefix = trimmed.get(..10)?;
            prefix.eq_ignore_ascii_case("seahelm://").then(|| &trimmed[10..])
        })?;
    let (host, query) = match rest.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (rest, None),
    };
    let host = host.trim_end_matches('/');
    if !host.eq_ignore_ascii_case("focus") {
        return None;
    }
    let mut target = FocusTarget::default();
    if let Some(q) = query {
        // Drop any fragment after `#`.
        let q = q.split('#').next().unwrap_or(q);
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "worktree" => target.worktree_path = percent_decode(v),
                "pane" => target.pane_session_key = percent_decode(v),
                _ => {}
            }
        }
    }
    Some(target)
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

/// Build the Windows `ToastGeneric` XML payload. When `target` is present,
/// sets `activationType="protocol" launch="seahelm://focus?..."` so clicking
/// the toast (or clicking it later in Notification Center) activates Seahelm
/// and jumps to that worktree/pane.
pub fn windows_toast_xml(title: &str, body: &str, target: Option<&FocusTarget>) -> String {
    let toast_open = match target {
        Some(t) => format!("<toast activationType=\"protocol\" launch=\"{}\">", xml_escape(&focus_url(t))),
        None => "<toast>".into(),
    };
    format!(
        "{toast_open}<visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        xml_escape(title),
        xml_escape(body),
    )
}

/// Show a banner. Fire-and-forget; a platform without a notifier shows
/// nothing.
pub fn deliver(title: &str, body: &str, target: Option<&FocusTarget>) {
    let result = platform_deliver(title, body, target);
    if let Err(e) = result {
        eprintln!("seahelm-gpui: notification: {e}");
    }
}

#[cfg(target_os = "macos")]
fn platform_deliver(title: &str, body: &str, _target: Option<&FocusTarget>) -> std::io::Result<()> {
    // AppleScript string literals: backslash and double quote escaped.
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("display notification \"{}\" with title \"{}\"", q(body), q(title));
    Command::new("osascript").args(["-e", &script]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_deliver(title: &str, body: &str, _target: Option<&FocusTarget>) -> std::io::Result<()> {
    Command::new("notify-send").args(["--app-name=Seahelm", title, body]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ())
}

#[cfg(windows)]
const WINDOWS_AUMID: &str = "Seahelm.GPUI";
#[cfg(windows)]
const POWERSHELL_AUMID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

#[cfg(windows)]
fn platform_deliver(title: &str, body: &str, target: Option<&FocusTarget>) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let xml = windows_toast_xml(title, body, target).replace('\'', "''");
    let script = format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null;\
         [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] > $null;\
         $x = New-Object Windows.Data.Xml.Dom.XmlDocument;\
         $x.LoadXml('{xml}');\
         $t = [Windows.UI.Notifications.ToastNotification]::new($x);\
         try {{ [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{WINDOWS_AUMID}').Show($t) }} \
         catch {{ [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{POWERSHELL_AUMID}').Show($t) }}"
    );
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Register the per-user `seahelm://` protocol handler and `Seahelm.GPUI`
/// AppUserModelId on Windows so clicking a toast notification launches this
/// executable with `--open-url "%1"` (which forwards the focus request to the
/// running window over `platform::activate_socket`). No-op on other OSes.
pub fn register_protocol() {
    #[cfg(windows)]
    windows_reg::register();
}

/// Send a `FocusTarget` to an already-running GPUI instance over the local
/// activation socket/pipe. Returns `true` if a running window accepted it.
pub fn send_focus(target: &FocusTarget) -> bool {
    #[cfg(windows)]
    windows_reg::allow_set_foreground();
    send_focus_at(&crate::platform::activate_socket(), target)
}

pub fn send_focus_at(path: &Path, target: &FocusTarget) -> bool {
    let Ok(mut stream) = crate::platform::connect(path) else { return false };
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let Ok(mut line) = serde_json::to_vec(target) else { return false };
    line.push(b'\n');
    if stream.write_all(&line).is_err() {
        return false;
    }
    let _ = stream.flush();
    let mut ack = String::new();
    BufReader::new(stream).read_line(&mut ack).is_ok() && ack.trim() == "ok"
}

/// Listen on `platform::activate_socket()` on a background thread and forward
/// incoming `FocusTarget` requests to `tx`.
pub fn listen_focus(tx: futures::channel::mpsc::UnboundedSender<FocusTarget>) {
    listen_focus_at(crate::platform::activate_socket(), tx);
}

pub fn listen_focus_at(path: PathBuf, tx: futures::channel::mpsc::UnboundedSender<FocusTarget>) {
    let _ = std::thread::Builder::new().name("seahelm-gpui-activate".into()).spawn(move || {
        // When restarting via `run.ps1`, the old instance's pipe handle may
        // linger for a moment while Windows tears it down; retry briefly.
        let mut listener = None;
        for attempt in 0..20 {
            if tx.is_closed() {
                return;
            }
            #[cfg(unix)]
            let _ = std::fs::remove_file(&path);
            match crate::platform::Listener::bind(&path) {
                Ok(l) => {
                    listener = Some(l);
                    break;
                }
                Err(e) => {
                    if attempt == 19 {
                        eprintln!("seahelm-gpui: activate listener bind {}: {e}", path.display());
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        let Some(listener) = listener else { return };
        while !tx.is_closed() {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
            let mut line = String::new();
            let mut reader = BufReader::new(stream);
            if reader.read_line(&mut line).is_ok() {
                if let Ok(target) = serde_json::from_str::<FocusTarget>(line.trim()) {
                    let mut stream = reader.into_inner();
                    let _ = stream.write_all(b"ok\n");
                    let _ = stream.flush();
                    if tx.unbounded_send(target).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(windows)]
mod windows_reg {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_WRITE: u32 = 0x0002_0006;
    const REG_SZ: u32 = 1;
    const ASFW_ANY: u32 = 0xFFFF_FFFF;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam_desired: u32,
            security_attributes: *const c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> u32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            value_type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> u32;
        fn RegCloseKey(hkey: isize) -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    }

    pub fn allow_set_foreground() {
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn set_sz(sub_key: &str, name: Option<&str>, value: &str) -> bool {
        let sub = wide(sub_key);
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, null(), 0, KEY_WRITE, null(), &mut hkey, null_mut())
        };
        if rc != 0 {
            return false;
        }
        let val = wide(value);
        let name_w = name.map(wide);
        let name_ptr = name_w.as_ref().map_or(null(), |w| w.as_ptr());
        let ok = unsafe {
            RegSetValueExW(hkey, name_ptr, 0, REG_SZ, val.as_ptr() as *const u8, (val.len() * 2) as u32) == 0
        };
        unsafe {
            RegCloseKey(hkey);
        }
        ok
    }

    fn find_icon(exe: &std::path::Path) -> Option<PathBuf> {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("seahelm.ico");
            if beside.exists() {
                return Some(beside);
            }
        }
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packaging\\windows\\seahelm.ico");
        dev.exists().then_some(dev)
    }

    pub fn register() {
        let Ok(exe) = std::env::current_exe() else { return };
        let exe_str = exe.to_string_lossy();
        let command = format!("\"{exe_str}\" --open-url \"%1\"");
        let default_icon = format!("\"{exe_str}\",0");

        set_sz(r"Software\Classes\seahelm", None, "URL:Seahelm Protocol");
        set_sz(r"Software\Classes\seahelm", Some("URL Protocol"), "");
        set_sz(r"Software\Classes\seahelm\DefaultIcon", None, &default_icon);
        set_sz(r"Software\Classes\seahelm\shell\open\command", None, &command);

        let aumid_key = format!(r"Software\Classes\AppUserModelId\{}", super::WINDOWS_AUMID);
        set_sz(&aumid_key, Some("DisplayName"), "Seahelm");
        if let Some(icon) = find_icon(&exe) {
            set_sz(&aumid_key, Some("IconUri"), &icon.to_string_lossy());
        }
    }
}

/// The client's own record of what happened, for comparing a stretch of
/// use against the macOS app's (`~/.config/seahelm/gpui-events.jsonl`): one
/// JSON line per event, with the wall-clock time. Rolls over past 10 MB.
pub fn log(kind: &str, detail: Value) {
    let path = crate::platform::config_dir().join("gpui-events.jsonl");
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let mut line = json!({"at": at, "event": kind});
    if let (Some(o), Value::Object(d)) = (line.as_object_mut(), detail) {
        o.extend(d);
    }
    if std::fs::metadata(&path).map(|m| m.len() > 10 << 20).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("jsonl.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_reads_as_its_worktree_and_what_happened() {
        let n = json!({"worktree_path": "/w/feat-x", "new_status": "Idle", "last_assistant_message": "Done.\n\nAll  tests pass.", "is_target_visible": false});
        assert_eq!(text(&n), Some(("feat-x finished".into(), "Done. All tests pass.".into())));
        let waiting = json!({"worktree_path": "/w/a", "new_status": "Waiting", "last_message": "Allow edit?"});
        assert_eq!(text(&waiting).unwrap().0, "a needs you");
    }

    #[test]
    fn a_notice_for_the_pane_on_screen_shows_nothing() {
        assert_eq!(text(&json!({"worktree_path": "/w/a", "new_status": "Idle", "is_target_visible": true})), None);
    }

    #[test]
    fn focus_url_roundtrips_windows_and_cjk_paths() {
        let orig = FocusTarget {
            worktree_path: r"C:\Users\Test\Documents\股权合作 & notes".into(),
            pane_session_key: "gpui-____-bd0c768f-2".into(),
        };
        let url = focus_url(&orig);
        assert!(url.starts_with("seahelm://focus?"));
        assert!(!url.contains(' '));
        assert_eq!(parse_focus_url(&url), Some(orig));
    }

    #[test]
    fn parse_focus_url_handles_partial_and_invalid_urls() {
        assert_eq!(
            parse_focus_url("SEAHELM://FOCUS/?pane=gpui-seahelm-1234#frag"),
            Some(FocusTarget { worktree_path: String::new(), pane_session_key: "gpui-seahelm-1234".into() })
        );
        assert_eq!(parse_focus_url("seahelm://focus"), Some(FocusTarget::default()));
        assert_eq!(parse_focus_url("seahelm://other?pane=x"), None);
        assert_eq!(parse_focus_url("https://example.com"), None);
    }

    #[test]
    fn windows_toast_xml_includes_protocol_launch_and_escapes_amp() {
        let t = FocusTarget {
            worktree_path: r"C:\w\seahelm".into(),
            pane_session_key: "gpui-seahelm-abc-1".into(),
        };
        let xml = windows_toast_xml("a & b", "line <1>", Some(&t));
        assert!(xml.starts_with("<toast activationType=\"protocol\" launch=\"seahelm://focus?worktree="));
        assert!(xml.contains("&amp;pane=gpui-seahelm-abc-1\""));
        assert!(xml.contains("<text>a &amp; b</text><text>line &lt;1&gt;</text>"));
        let plain = windows_toast_xml("hi", "there", None);
        assert!(plain.starts_with("<toast><visual>"));
    }

    #[test]
    fn focus_ipc_roundtrips_over_local_socket() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let sock = if cfg!(windows) {
            PathBuf::from(format!(r"\\.\pipe\seahelm-gpui-activate-test-{}-{stamp}", std::process::id()))
        } else {
            std::env::temp_dir().join(format!("seahelm-gpui-activate-test-{}-{stamp}.sock", std::process::id()))
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        listen_focus_at(sock.clone(), tx);

        let want = FocusTarget {
            worktree_path: r"C:\Users\Test\Documents\workspace\seahelm".into(),
            pane_session_key: "gpui-seahelm-e4e407e3-2".into(),
        };
        let mut sent = false;
        for _ in 0..40 {
            if send_focus_at(&sock, &want) {
                sent = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(sent, "client should reach activation listener");
        let got = futures::executor::block_on(async {
            use futures::StreamExt;
            rx.next().await
        });
        assert_eq!(got, Some(want));
        #[cfg(unix)]
        let _ = std::fs::remove_file(&sock);
    }
}
