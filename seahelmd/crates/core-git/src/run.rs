//! Running git: `git -C <dir> …` with a deadline, stdout read while the
//! child runs (a diff runs to hundreds of KB and would fill the pipe).

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// One invocation's deadline. A cold branch diff over a big repo can take a
/// few seconds; a wedged volume must not park the caller for ever.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// What one git run gave: its exit code (None when it was killed at the
/// deadline or never started) and its stdout.
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// `git -C dir args…`, stdin closed, stderr dropped.
pub fn capture(dir: &str, args: &[&str]) -> Output {
    capture_with(dir, args, TIMEOUT)
}

pub fn capture_with(dir: &str, args: &[&str], timeout: Duration) -> Output {
    let failed = Output {
        code: None,
        stdout: Vec::new(),
    };
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Never prompt (a credential helper, an editor): there is no one to answer.
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    let Ok(mut child) = cmd.spawn() else {
        return failed;
    };
    let Some(mut out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return failed;
    };
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = reader.join().unwrap_or_default();
    Output { code, stdout }
}

/// stdout as text when git exits 0.
pub fn text(dir: &str, args: &[&str]) -> Option<String> {
    let out = capture(dir, args);
    out.ok()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Trimmed stdout when git exits 0 and printed something.
pub fn line(dir: &str, args: &[&str]) -> Option<String> {
    text(dir, args)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn succeeds(dir: &str, args: &[&str]) -> bool {
    capture(dir, args).ok()
}
