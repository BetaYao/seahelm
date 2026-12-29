//! Application updates for the GPUI client.
//!
//! - **macOS**: embeds a small Swift dylib (`libSeahelmGPUIUpdater.dylib`) that
//!   bridges to Sparkle 2 (with EdDSA-signed appcasts) and AppKit's About panel.
//! - **Windows & Linux**: checks GitHub Releases in-app (`UpdateController`),
//!   downloads the platform artifact with live progress, verifies its byte size
//!   and SHA-256 digest against the release metadata, and hands off installation
//!   to Inno Setup (Windows) or an atomic in-place binary swap (Linux) on
//!   explicit user confirmation ("Restart & Update").

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, EventEmitter};
use serde_json::{json, Value};

use crate::user_config;

pub const RELEASES_PAGE: &str = "https://github.com/BetaYao/seahelm/releases/latest";
const LATEST_API_URL: &str = "https://api.github.com/repos/BetaYao/seahelm/releases/latest";

#[cfg(not(target_os = "macos"))]
const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(15);
const PROGRESS_POLL_EVERY: Duration = Duration::from_millis(150);

const PHASE_DOWNLOADING: u8 = 0;
const PHASE_VERIFYING: u8 = 1;

/// The version baked into this binary by `build.rs` (from `SEAHELM_VERSION` in
/// CI releases, else `project.yml`'s `MARKETING_VERSION`, else Cargo's version).
pub fn current_version() -> &'static str {
    env!("SEAHELM_APP_VERSION")
}

/// Emitted by `UpdateController` whenever its visible state changes.
pub struct StateChanged;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Normalized version string without leading `v` (e.g. `2.0.119`).
    pub version: String,
    /// Human-readable release page URL.
    pub html_url: String,
    /// Matching asset filename for this OS/architecture, if published.
    pub asset_name: Option<String>,
    /// Direct download URL for the matching asset, if published.
    pub download_url: Option<String>,
    /// Expected byte length reported by GitHub Releases API.
    pub asset_size: Option<u64>,
    /// Expected lowercase hex SHA-256 digest from GitHub's `assets[].digest`.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying(ReleaseInfo),
    ReadyToInstall {
        release: ReleaseInfo,
        staged_path: PathBuf,
    },
    Installing(ReleaseInfo),
    Failed {
        message: String,
        retry: Option<ReleaseInfo>,
        html_url: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoUpdatePrefs {
    pub enabled: bool,
    pub check_interval_hours: u64,
    pub skipped_version: Option<String>,
}

pub fn read_prefs() -> AutoUpdatePrefs {
    let preferences = user_config::read();
    let update = preferences.get("auto_update");
    let enabled = update
        .and_then(|v| v.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let check_interval_hours = update
        .and_then(|v| v.get("check_interval_hours"))
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1);
    let skipped_version = update
        .and_then(|v| v.get("skipped_version"))
        .and_then(Value::as_str)
        .map(normalize_version)
        .filter(|s| !s.is_empty());
    AutoUpdatePrefs { enabled, check_interval_hours, skipped_version }
}

/// Shared updater state for `Workspace` (bottom-left sidebar update card) and
/// `SettingsPage` (Settings ▸ General ▸ Updates). On macOS, Sparkle owns the
/// lifecycle so this controller stays idle.
pub struct UpdateController {
    state: UpdateState,
    banner_dismissed: bool,
    auto_check: bool,
    generation: u64,
}

impl EventEmitter<StateChanged> for UpdateController {}

impl UpdateController {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let prefs = read_prefs();
        let this = Self {
            state: UpdateState::Idle,
            banner_dismissed: false,
            auto_check: prefs.enabled,
            generation: 0,
        };
        #[cfg(not(target_os = "macos"))]
        Self::start_periodic_loop(cx);
        #[cfg(target_os = "macos")]
        let _ = cx;
        this
    }

    pub fn state(&self) -> &UpdateState {
        &self.state
    }

    pub fn auto_check(&self) -> bool {
        self.auto_check
    }

    pub fn banner_visible(&self) -> bool {
        if cfg!(target_os = "macos") || self.banner_dismissed {
            return false;
        }
        matches!(
            self.state,
            UpdateState::Available(_)
                | UpdateState::Downloading { .. }
                | UpdateState::Verifying(_)
                | UpdateState::ReadyToInstall { .. }
                | UpdateState::Installing(_)
                | UpdateState::Failed { .. }
        )
    }

    pub fn reload_prefs(&mut self, cx: &mut Context<Self>) {
        let enabled = read_prefs().enabled;
        if self.auto_check != enabled {
            self.auto_check = enabled;
            self.notify_changed(cx);
        }
    }

    pub fn set_auto_check(&mut self, enabled: bool, cx: &mut Context<Self>) -> Result<(), String> {
        user_config::set_in("auto_update", "enabled", json!(enabled))?;
        self.auto_check = enabled;
        self.notify_changed(cx);
        Ok(())
    }

    /// Manual check triggered by the user from Settings.
    pub fn check_now(&mut self, cx: &mut Context<Self>) {
        if cfg!(target_os = "macos") {
            return;
        }
        if self.is_busy() {
            return;
        }
        self.banner_dismissed = false;
        self.start_check(true, cx);
    }

    /// Starts downloading & verifying the pending release (or retries a failed
    /// download).
    pub fn download_update(&mut self, cx: &mut Context<Self>) {
        if cfg!(target_os = "macos") {
            return;
        }
        let release = match &self.state {
            UpdateState::Available(r) => r.clone(),
            UpdateState::Failed { retry: Some(r), .. } => r.clone(),
            _ => return,
        };
        if release.download_url.is_none() || release.asset_name.is_none() {
            cx.open_url(&release.html_url);
            return;
        }

        self.banner_dismissed = false;
        self.generation = self.generation.wrapping_add(1);
        let token = self.generation;
        let total = release.asset_size;
        self.state = UpdateState::Downloading { release: release.clone(), downloaded: 0, total };
        self.notify_changed(cx);

        let progress = Arc::new(AtomicU64::new(0));
        let phase = Arc::new(AtomicU8::new(PHASE_DOWNLOADING));
        let done = Arc::new(AtomicBool::new(false));

        let p_bg = progress.clone();
        let ph_bg = phase.clone();
        let d_bg = done.clone();
        let rel_bg = release.clone();
        let worker = cx.background_executor().spawn(async move {
            let result = download_and_prepare(&rel_bg, p_bg, ph_bg);
            d_bg.store(true, Ordering::Release);
            result
        });

        let p_poll = progress;
        let ph_poll = phase;
        let d_poll = done;
        let rel_poll = release.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(PROGRESS_POLL_EVERY).await;
            if d_poll.load(Ordering::Acquire) {
                break;
            }
            let downloaded = p_poll.load(Ordering::Relaxed);
            let cur_phase = ph_poll.load(Ordering::Relaxed);
            let keep = this.update(cx, |u, cx| {
                if u.generation != token {
                    return false;
                }
                if cur_phase == PHASE_VERIFYING {
                    if !matches!(u.state, UpdateState::Verifying(_)) {
                        u.state = UpdateState::Verifying(rel_poll.clone());
                        u.notify_changed(cx);
                    }
                } else {
                    let changed = if let UpdateState::Downloading { downloaded: ref mut cur, .. } = u.state {
                        if *cur != downloaded {
                            *cur = downloaded;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if changed {
                        u.notify_changed(cx);
                    }
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |u, cx| {
                if u.generation != token {
                    return;
                }
                match result {
                    Ok(staged_path) => {
                        u.state = UpdateState::ReadyToInstall { release, staged_path };
                    }
                    Err(message) => {
                        let html_url = Some(release.html_url.clone());
                        u.state = UpdateState::Failed { message, retry: Some(release), html_url };
                    }
                }
                u.notify_changed(cx);
            });
        })
        .detach();
    }

    /// Launches the platform installer (or performs the atomic Linux swap) and
    /// quits this process so the updated binary can take over cleanly.
    pub fn install_and_restart(&mut self, cx: &mut Context<Self>) {
        if cfg!(target_os = "macos") {
            return;
        }
        let (release, staged_path) = match &self.state {
            UpdateState::ReadyToInstall { release, staged_path } => (release.clone(), staged_path.clone()),
            _ => return,
        };
        self.generation = self.generation.wrapping_add(1);
        let token = self.generation;
        self.state = UpdateState::Installing(release.clone());
        self.notify_changed(cx);

        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { launch_installer(&staged_path) }).await;
            let _ = this.update(cx, |u, cx| {
                if u.generation != token {
                    return;
                }
                match res {
                    Ok(()) => {
                        cx.quit();
                    }
                    Err(message) => {
                        let html_url = Some(release.html_url.clone());
                        u.state = UpdateState::Failed { message, retry: Some(release), html_url };
                        u.notify_changed(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Persists `auto_update.skipped_version` so background checks stop
    /// prompting for this release.
    pub fn skip_version(&mut self, cx: &mut Context<Self>) {
        let version = match &self.state {
            UpdateState::Available(r) => Some(r.version.clone()),
            UpdateState::ReadyToInstall { release, .. } => Some(release.version.clone()),
            UpdateState::Failed { retry: Some(r), .. } => Some(r.version.clone()),
            _ => None,
        };
        if let Some(version) = version {
            let _ = user_config::set_in("auto_update", "skipped_version", json!(version));
        }
        self.generation = self.generation.wrapping_add(1);
        self.state = UpdateState::Idle;
        self.banner_dismissed = false;
        self.notify_changed(cx);
    }

    /// Hides the banner for this session without permanently skipping the
    /// version (Settings still shows the update status).
    pub fn dismiss_banner(&mut self, cx: &mut Context<Self>) {
        self.banner_dismissed = true;
        self.notify_changed(cx);
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Verifying(_)
                | UpdateState::Installing(_)
        )
    }

    fn notify_changed(&self, cx: &mut Context<Self>) {
        cx.emit(StateChanged);
        cx.notify();
    }

    #[cfg(not(target_os = "macos"))]
    fn start_periodic_loop(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTUP_CHECK_DELAY).await;
            loop {
                let prefs = read_prefs();
                let wait = Duration::from_secs(prefs.check_interval_hours.saturating_mul(3600));
                if prefs.enabled {
                    let keep = this.update(cx, |u, cx| {
                        u.auto_check = true;
                        if matches!(u.state, UpdateState::Idle | UpdateState::UpToDate { .. }) {
                            u.start_check(false, cx);
                        }
                    });
                    if keep.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    fn start_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let token = self.generation;
        if manual {
            self.state = UpdateState::Checking;
            self.notify_changed(cx);
        }

        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { fetch_latest_release() }).await;
            let _ = this.update(cx, |u, cx| {
                if u.generation != token {
                    return;
                }
                match result {
                    Ok(release) => {
                        if is_newer(&release.version, current_version()) {
                            let skipped = read_prefs().skipped_version;
                            if !manual && skipped.as_deref() == Some(release.version.as_str()) {
                                u.state = UpdateState::Idle;
                            } else {
                                if manual && skipped.as_deref() == Some(release.version.as_str()) {
                                    let _ = user_config::set_in("auto_update", "skipped_version", Value::Null);
                                }
                                u.banner_dismissed = false;
                                u.state = UpdateState::Available(release);
                            }
                        } else if manual {
                            u.state = UpdateState::UpToDate { latest: release.version };
                        } else {
                            u.state = UpdateState::Idle;
                        }
                    }
                    Err(message) => {
                        if manual {
                            u.state = UpdateState::Failed {
                                message,
                                retry: None,
                                html_url: Some(RELEASES_PAGE.to_string()),
                            };
                        } else {
                            eprintln!("seahelm-gpui: background update check failed: {message}");
                            u.state = UpdateState::Idle;
                        }
                    }
                }
                u.notify_changed(cx);
            });
        })
        .detach();
    }
}

/// Formats a byte count cleanly for progress labels (`5.4 MB`, `820 KB`).
pub fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).to_string()
}

/// Returns `true` when `candidate` is strictly newer than `current`.
/// Compares numeric dot-separated components (`2.0.10 > 2.0.9`) and treats a
/// stable release as newer than a prerelease with the same numeric core
/// (`2.0.10 > 2.0.10-rc.1`).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let Some(cand) = parse_version(candidate) else { return false };
    let Some(curr) = parse_version(current) else { return false };
    let max_len = cand.core.len().max(curr.core.len());
    for i in 0..max_len {
        let a = cand.core.get(i).copied().unwrap_or(0);
        let b = curr.core.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    match (&cand.pre, &curr.pre) {
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => a > b,
        (None, None) => false,
    }
}

struct ParsedVersion {
    core: Vec<u64>,
    pre: Option<String>,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let clean = normalize_version(raw);
    if clean.is_empty() {
        return None;
    }
    let without_build = clean.split('+').next().unwrap_or(&clean);
    let (core_str, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (without_build, None),
    };
    let mut core = Vec::new();
    for part in core_str.split('.') {
        if part.is_empty() {
            return None;
        }
        core.push(part.parse::<u64>().ok()?);
    }
    if core.is_empty() {
        return None;
    }
    Some(ParsedVersion { core, pre })
}

fn expected_asset_name(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86_64") => Some("seahelm-gpui-windows-x86_64-setup.exe"),
        ("windows", "aarch64") => Some("seahelm-gpui-windows-arm64-setup.exe"),
        ("linux", "x86_64") => Some("seahelm-gpui-linux-x86_64.tar.gz"),
        ("linux", "aarch64") => Some("seahelm-gpui-linux-arm64.tar.gz"),
        _ => None,
    }
}

fn parse_release_json(body: &str, os: &str, arch: &str) -> Result<ReleaseInfo, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("invalid release metadata: {e}"))?;
    if root.get("draft").and_then(Value::as_bool).unwrap_or(false)
        || root.get("prerelease").and_then(Value::as_bool).unwrap_or(false)
    {
        return Err("latest release is a draft or prerelease".into());
    }
    let tag = root
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "release metadata missing tag_name".to_string())?
        .to_string();
    let version = normalize_version(&tag);
    if version.is_empty() {
        return Err("release tag_name is empty".into());
    }
    let html_url = root
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("https://"))
        .unwrap_or(RELEASES_PAGE)
        .to_string();

    let wanted = expected_asset_name(os, arch);
    let mut asset_name = None;
    let mut download_url = None;
    let mut asset_size = None;
    let mut sha256 = None;

    if let (Some(wanted), Some(assets)) = (wanted, root.get("assets").and_then(Value::as_array)) {
        if let Some(asset) = assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(wanted)) {
            if let Some(url) = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .filter(|u| u.starts_with("https://"))
            {
                asset_name = Some(wanted.to_string());
                download_url = Some(url.to_string());
                asset_size = asset.get("size").and_then(Value::as_u64);
                sha256 = asset
                    .get("digest")
                    .and_then(Value::as_str)
                    .and_then(parse_sha256_digest);
            }
        }
    }

    Ok(ReleaseInfo { version, html_url, asset_name, download_url, asset_size, sha256 })
}

fn parse_sha256_digest(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix("sha256:")?.trim().to_ascii_lowercase();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

fn user_agent() -> String {
    format!("seahelm-gpui/{}", current_version())
}

fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let body = http_get_text(LATEST_API_URL)?;
    parse_release_json(&body, std::env::consts::OS, std::env::consts::ARCH)
}

fn http_get_text(url: &str) -> Result<String, String> {
    let ua = format!("User-Agent: {}", user_agent());
    let curl = crate::platform::command("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "-H",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .output();

    match curl {
        Ok(out) if out.status.success() => {
            String::from_utf8(out.stdout).map_err(|e| format!("response was not UTF-8: {e}"))
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() {
                format!("HTTP request failed (exit {})", out.status)
            } else {
                format!("failed to check updates: {err}")
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => http_get_text_fallback(url),
        Err(e) => Err(format!("failed to run curl: {e}")),
    }
}

#[cfg(target_os = "windows")]
fn http_get_text_fallback(url: &str) -> Result<String, String> {
    let script = format!(
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         $h = @{{ 'User-Agent' = '{}'; 'Accept' = 'application/vnd.github+json' }}; \
         (Invoke-WebRequest -Uri '{}' -Headers $h -UseBasicParsing -TimeoutSec 30).Content",
        ps_escape(&user_agent()),
        ps_escape(url),
    );
    let out = crate::platform::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| format!("failed to run PowerShell: {e}"))?;
    if out.status.success() {
        String::from_utf8(out.stdout).map_err(|e| format!("response was not UTF-8: {e}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "update check failed".into() } else { err })
    }
}

#[cfg(not(target_os = "windows"))]
fn http_get_text_fallback(url: &str) -> Result<String, String> {
    let out = crate::platform::command("wget")
        .args([
            "-qO-",
            "--timeout=30",
            &format!("--header=User-Agent: {}", user_agent()),
            "--header=Accept: application/vnd.github+json",
            url,
        ])
        .output()
        .map_err(|e| format!("neither curl nor wget is available ({e})"))?;
    if out.status.success() {
        String::from_utf8(out.stdout).map_err(|e| format!("response was not UTF-8: {e}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "update check failed".into() } else { err })
    }
}

fn staging_dir(version: &str) -> PathBuf {
    let safe: String = version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    std::env::temp_dir().join("seahelm-gpui-update").join(safe)
}

fn download_and_prepare(
    release: &ReleaseInfo,
    progress: Arc<AtomicU64>,
    phase: Arc<AtomicU8>,
) -> Result<PathBuf, String> {
    let url = release
        .download_url
        .as_deref()
        .ok_or_else(|| "no downloadable package for this platform".to_string())?;
    let asset_name = release
        .asset_name
        .as_deref()
        .ok_or_else(|| "no package name for this platform".to_string())?;

    let dir = staging_dir(&release.version);
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create staging directory: {e}"))?;
    let dest = dir.join(asset_name);

    // Reuse an already downloaded file if it passes full verification.
    let cached_ok = dest.is_file() && verify_artifact(&dest, release).is_ok();
    if !cached_ok {
        let part = dir.join(format!("{asset_name}.part"));
        let _ = fs::remove_file(&part);
        download_file_with_progress(url, &part, &progress)?;

        phase.store(PHASE_VERIFYING, Ordering::Release);
        if let Err(e) = verify_artifact(&part, release) {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        if dest.exists() {
            let _ = fs::remove_file(&dest);
        }
        fs::rename(&part, &dest).map_err(|e| format!("cannot finalize downloaded file: {e}"))?;
    } else {
        if let Ok(meta) = fs::metadata(&dest) {
            progress.store(meta.len(), Ordering::Relaxed);
        }
        phase.store(PHASE_VERIFYING, Ordering::Release);
    }

    prepare_staged_artifact(&dir, &dest)
}

fn download_file_with_progress(url: &str, part: &Path, progress: &Arc<AtomicU64>) -> Result<(), String> {
    let ua = format!("User-Agent: {}", user_agent());
    let mut cmd = crate::platform::command("curl");
    cmd.args([
        "-fsSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "600",
        "-H",
        &ua,
        "-o",
    ])
    .arg(part)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => spawn_download_fallback(url, part)?,
        Err(e) => return Err(format!("failed to start download: {e}")),
    };

    loop {
        if let Ok(meta) = fs::metadata(part) {
            progress.store(meta.len(), Ordering::Relaxed);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Ok(meta) = fs::metadata(part) {
                    progress.store(meta.len(), Ordering::Relaxed);
                }
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err);
                }
                let msg = err.trim();
                return Err(if msg.is_empty() {
                    format!("download failed (exit {status})")
                } else {
                    format!("download failed: {msg}")
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(120)),
            Err(e) => return Err(format!("download wait failed: {e}")),
        }
    }
}

#[cfg(target_os = "windows")]
fn spawn_download_fallback(url: &str, part: &Path) -> Result<std::process::Child, String> {
    let script = format!(
        "$ProgressPreference = 'SilentlyContinue'; \
         [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing -TimeoutSec 600",
        ps_escape(url),
        ps_escape(&part.to_string_lossy()),
    );
    crate::platform::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start PowerShell download: {e}"))
}

#[cfg(not(target_os = "windows"))]
fn spawn_download_fallback(url: &str, part: &Path) -> Result<std::process::Child, String> {
    crate::platform::command("wget")
        .args([
            "-q",
            "--timeout=600",
            &format!("--header=User-Agent: {}", user_agent()),
            "-O",
        ])
        .arg(part)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("neither curl nor wget is available ({e})"))
}

fn verify_artifact(path: &Path, release: &ReleaseInfo) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("downloaded file unreadable: {e}"))?;
    let actual_size = meta.len();
    if actual_size < 1024 {
        return Err("downloaded file is unexpectedly small".into());
    }
    if let Some(expected_size) = release.asset_size {
        if actual_size != expected_size {
            return Err(format!(
                "downloaded file size mismatch (got {actual_size} bytes, expected {expected_size})"
            ));
        }
    }
    if let Some(expected_hash) = release.sha256.as_deref() {
        let actual_hash = sha256_file(path)?;
        if actual_hash != expected_hash {
            return Err("downloaded file checksum verification failed".into());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn prepare_staged_artifact(staging_root: &Path, archive: &Path) -> Result<PathBuf, String> {
    let extract_dir = staging_root.join("extracted");
    if extract_dir.exists() {
        let _ = fs::remove_dir_all(&extract_dir);
    }
    fs::create_dir_all(&extract_dir).map_err(|e| format!("cannot create extract directory: {e}"))?;

    let out = crate::platform::command("tar")
        .args(["-xzf"])
        .arg(archive)
        .args(["-C"])
        .arg(&extract_dir)
        .arg("--no-same-owner")
        .output()
        .map_err(|e| format!("failed to run tar: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "failed to extract update archive".into()
        } else {
            format!("failed to extract update archive: {err}")
        });
    }

    find_extracted_bundle_dir(&extract_dir)
        .ok_or_else(|| "extracted archive does not contain seahelm-gpui".to_string())
}

#[cfg(not(target_os = "linux"))]
fn prepare_staged_artifact(_staging_root: &Path, artifact: &Path) -> Result<PathBuf, String> {
    Ok(artifact.to_path_buf())
}

#[allow(dead_code)]
fn find_extracted_bundle_dir(extract_dir: &Path) -> Option<PathBuf> {
    if extract_dir.join("seahelm-gpui").is_file() {
        return Some(extract_dir.to_path_buf());
    }
    let entries = fs::read_dir(extract_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("seahelm-gpui").is_file() {
            return Some(path);
        }
    }
    None
}

fn looks_like_dev_build(exe: &Path) -> bool {
    let Some(parent) = exe.parent() else { return false };
    let Some(profile) = parent.file_name().and_then(|n| n.to_str()) else { return false };
    if profile != "debug" && profile != "release" {
        return false;
    }
    let Some(grand) = parent.parent() else { return false };
    if grand.file_name().and_then(|n| n.to_str()) == Some("target") {
        return true;
    }
    grand
        .parent()
        .and_then(|gg| gg.file_name())
        .and_then(|n| n.to_str())
        == Some("target")
}

#[cfg(target_os = "windows")]
fn launch_installer(setup_exe: &Path) -> Result<(), String> {
    if !setup_exe.is_file() {
        return Err("downloaded installer is missing".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate current executable: {e}"))?;
    if looks_like_dev_build(&exe) {
        return Err(format!(
            "Running from a Cargo build directory; run the downloaded installer manually: {}",
            setup_exe.display()
        ));
    }
    let install_dir = exe
        .parent()
        .ok_or_else(|| "cannot determine installation directory".to_string())?;
    let staging_root = setup_exe.parent().unwrap_or(setup_exe);
    let script_path = std::env::temp_dir().join(format!("seahelm-apply-update-{}.ps1", std::process::id()));
    let script = windows_update_script(std::process::id(), setup_exe, install_dir, staging_root, &script_path);
    fs::write(&script_path, script).map_err(|e| format!("cannot write update helper script: {e}"))?;

    crate::platform::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot launch update helper: {e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn launch_installer(bundle_dir: &Path) -> Result<(), String> {
    if !bundle_dir.join("seahelm-gpui").is_file() {
        return Err("staged update directory is incomplete".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate current executable: {e}"))?;
    if looks_like_dev_build(&exe) {
        return Err(format!(
            "Running from a Cargo build directory; update files are staged at {}",
            bundle_dir.display()
        ));
    }
    let install_dir = exe
        .parent()
        .ok_or_else(|| "cannot determine installation directory".to_string())?;

    // Verify write permission before modifying any file.
    let probe = install_dir.join(format!(".seahelm-update-probe-{}", std::process::id()));
    fs::write(&probe, b"ok").map_err(|e| {
        format!(
            "Install directory {} is not writable ({e}); unpack the release manually.",
            install_dir.display()
        )
    })?;
    let _ = fs::remove_file(&probe);

    // Copy each file into the same filesystem and atomically rename into place.
    // On Linux, replacing a running binary via rename keeps the running inode alive.
    let entries = fs::read_dir(bundle_dir).map_err(|e| format!("cannot read staged update: {e}"))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let name = entry.file_name();
        let tmp = install_dir.join(format!(".{}.seahelm-new", name.to_string_lossy()));
        let dst = install_dir.join(&name);
        fs::copy(&src, &tmp).map_err(|e| format!("failed to stage {}: {e}", name.to_string_lossy()))?;
        if let Ok(meta) = fs::metadata(&src) {
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        fs::rename(&tmp, &dst).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("failed to replace {}: {e}", name.to_string_lossy())
        })?;
    }

    // Stop this installation's background helper daemons so the relaunched
    // client starts their updated versions; leave seahelmd running so terminal
    // sessions survive.
    for daemon in ["seahelm-gateway", "seahelm-core"] {
        let pattern = install_dir.join(daemon).to_string_lossy().into_owned();
        let _ = crate::platform::command("pkill")
            .args(["-TERM", "-f", &pattern])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    // Relaunch the newly installed client detached.
    let new_exe = install_dir.join("seahelm-gpui");
    crate::platform::command(&new_exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("updated binaries installed, but failed to relaunch {}: {e}", new_exe.display()))?;

    // Best-effort cleanup of the version staging folder.
    if let Some(version_dir) = bundle_dir.parent().and_then(Path::parent) {
        if version_dir.starts_with(std::env::temp_dir().join("seahelm-gpui-update")) {
            let _ = fs::remove_dir_all(version_dir);
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn launch_installer(_staged_path: &Path) -> Result<(), String> {
    Err("in-app installation is handled by Sparkle on macOS".into())
}

#[allow(dead_code)]
fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

#[allow(dead_code)]
fn windows_update_script(
    parent_pid: u32,
    setup_exe: &Path,
    install_dir: &Path,
    staging_root: &Path,
    self_script: &Path,
) -> String {
    let setup = ps_escape(&setup_exe.to_string_lossy());
    let dir = ps_escape(&install_dir.to_string_lossy());
    let staging = ps_escape(&staging_root.to_string_lossy());
    let script = ps_escape(&self_script.to_string_lossy());
    format!(
        "$ErrorActionPreference = 'SilentlyContinue'\r\n\
         $parentPid = {parent_pid}\r\n\
         $setup = '{setup}'\r\n\
         $installDir = '{dir}'\r\n\
         $staging = '{staging}'\r\n\
         $selfScript = '{script}'\r\n\
         for ($i = 0; $i -lt 60; $i++) {{\r\n\
           if (-not (Get-Process -Id $parentPid -ErrorAction SilentlyContinue)) {{ break }}\r\n\
           Start-Sleep -Milliseconds 250\r\n\
         }}\r\n\
         $daemon = Join-Path $installDir 'seahelmd.exe'\r\n\
         $oldDaemon = Join-Path $installDir 'seahelmd.exe.old'\r\n\
         if (Test-Path -LiteralPath $oldDaemon) {{ Remove-Item -LiteralPath $oldDaemon -Force -ErrorAction SilentlyContinue }}\r\n\
         if (Test-Path -LiteralPath $daemon) {{ Rename-Item -LiteralPath $daemon -NewName 'seahelmd.exe.old' -Force -ErrorAction SilentlyContinue }}\r\n\
         Unblock-File -LiteralPath $setup -ErrorAction SilentlyContinue\r\n\
         $setupArgs = '/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CLOSEAPPLICATIONS /DIR=\"' + $installDir + '\"'\r\n\
         $proc = Start-Process -FilePath $setup -ArgumentList $setupArgs -Wait -PassThru\r\n\
         $appExe = Join-Path $installDir 'seahelm-gpui.exe'\r\n\
         if ($proc -and $proc.ExitCode -eq 0 -and (Test-Path -LiteralPath $appExe)) {{\r\n\
           Start-Process -FilePath $appExe\r\n\
         }}\r\n\
         Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue\r\n\
         Remove-Item -LiteralPath $selfScript -Force -ErrorAction SilentlyContinue\r\n"
    )
}

// ---------------------------------------------------------------------------
// Pure-Rust SHA-256 (FIPS 180-4) so checksum verification requires no extra
// crate dependencies and works identically on Windows, Linux and macOS.
// ---------------------------------------------------------------------------

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const H0: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Self {
        Self { state: Self::H0, buf: [0; 64], buf_len: 0, total_len: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let o = i * 4;
            w[i] = u32::from_be_bytes([block[o], block[o + 1], block[o + 2], block[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }

        let next = [a, b, c, d, e, f, g, h];
        for i in 0..8 {
            self.state[i] = self.state[i].wrapping_add(next[i]);
        }
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("cannot read file for checksum: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("failed reading file for checksum: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

// ---------------------------------------------------------------------------
// macOS Sparkle bridge (unchanged) + Windows startup cleanup
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::OnceLock;

    #[link(name = "System")]
    unsafe extern "C" {
        fn dlopen(path: *const libc::c_char, mode: libc::c_int) -> *mut libc::c_void;
        fn dlsym(handle: *mut libc::c_void, symbol: *const libc::c_char) -> *mut libc::c_void;
    }

    /// The loaded dylib, or none outside an app bundle (`cargo run`, the
    /// standalone --session terminal).
    fn library() -> Option<usize> {
        static HANDLE: OnceLock<Option<usize>> = OnceLock::new();
        *HANDLE.get_or_init(|| {
            let executable = std::env::current_exe().ok()?;
            let contents = executable.parent()?.parent()?;
            let library = contents.join("Frameworks/libSeahelmGPUIUpdater.dylib");
            if !library.is_file() {
                return None;
            }
            let path = CString::new(library.as_os_str().as_bytes()).ok()?;
            // SAFETY: a plain dlopen of our own bundled dylib; it stays loaded
            // for the life of the process.
            let handle = unsafe { dlopen(path.as_ptr(), libc::RTLD_NOW) };
            if handle.is_null() {
                eprintln!("seahelm-gpui: cannot load Sparkle updater dylib");
                return None;
            }
            Some(handle as usize)
        })
    }

    fn symbol(name: &CStr) -> Option<*mut libc::c_void> {
        let handle = library()?;
        // SAFETY: `handle` came from dlopen and is never closed.
        let sym = unsafe { dlsym(handle as *mut libc::c_void, name.as_ptr()) };
        if sym.is_null() {
            eprintln!("seahelm-gpui: updater dylib has no {name:?}");
            return None;
        }
        Some(sym)
    }

    pub fn start() {
        let Some(sym) = symbol(c"seahelm_gpui_start_updater") else { return };
        let prefs = super::read_prefs();
        let interval_hours = prefs.check_interval_hours.clamp(1, i32::MAX as u64 / 3600) as i32;
        type StartUpdater = unsafe extern "C" fn(libc::c_int, libc::c_int);
        // SAFETY: the shipped dylib exports this exact C ABI symbol.
        unsafe {
            let start: StartUpdater = std::mem::transmute(sym);
            start(i32::from(prefs.enabled), interval_hours);
        }
    }

    fn call(name: &CStr) -> bool {
        let Some(sym) = symbol(name) else { return false };
        type Call = unsafe extern "C" fn();
        // SAFETY: the shipped dylib exports these as `() -> ()` C functions.
        unsafe {
            let f: Call = std::mem::transmute(sym);
            f();
        }
        true
    }

    pub fn check_for_updates() -> bool {
        call(c"seahelm_gpui_check_for_updates")
    }

    pub fn show_about() -> bool {
        call(c"seahelm_gpui_show_about")
    }
}

#[cfg(target_os = "macos")]
pub use mac::{check_for_updates, show_about, start};

#[cfg(not(target_os = "macos"))]
pub fn start() {
    #[cfg(target_os = "windows")]
    {
        // Best-effort cleanup of a previous update's renamed seahelmd binary
        // once the old daemon has exited.
        if let Some(old) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("seahelmd.exe.old")))
        {
            if old.is_file() {
                let _ = fs::remove_file(old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_bytes(data: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(data);
        h.finalize_hex()
    }

    #[test]
    fn compares_versions_semantically() {
        assert!(is_newer("2.0.119", "2.0.118"));
        assert!(is_newer("v2.0.10", "2.0.9"));
        assert!(is_newer("2.1.0", "2.0.99"));
        assert!(is_newer("3.0.0", "2.99.99"));
        assert!(is_newer("2.0.10", "2.0.10-rc.1"));
        assert!(!is_newer("2.0.10-rc.1", "2.0.10"));
        assert!(!is_newer("2.0.118", "2.0.118"));
        assert!(!is_newer("v2.0.117", "2.0.118"));
        assert!(!is_newer("", "2.0.118"));
    }

    #[test]
    fn parses_github_release_for_each_platform() {
        let sample = r#"{
            "tag_name": "v2.0.118",
            "html_url": "https://github.com/BetaYao/seahelm/releases/tag/v2.0.118",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "seahelm-gpui-windows-x86_64-setup.exe",
                    "browser_download_url": "https://github.com/BetaYao/seahelm/releases/download/v2.0.118/seahelm-gpui-windows-x86_64-setup.exe",
                    "size": 13230894,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                },
                {
                    "name": "seahelm-gpui-windows-arm64-setup.exe",
                    "browser_download_url": "https://github.com/BetaYao/seahelm/releases/download/v2.0.118/seahelm-gpui-windows-arm64-setup.exe",
                    "size": 11139121
                },
                {
                    "name": "seahelm-gpui-linux-x86_64.tar.gz",
                    "browser_download_url": "https://github.com/BetaYao/seahelm/releases/download/v2.0.118/seahelm-gpui-linux-x86_64.tar.gz",
                    "size": 22682088,
                    "digest": "sha256:f28d3521a62b459692d47204296c8c75ab0af257a675c464154ba9a32a272640"
                }
            ]
        }"#;

        let win_x64 = parse_release_json(sample, "windows", "x86_64").unwrap();
        assert_eq!(win_x64.version, "2.0.118");
        assert_eq!(win_x64.asset_name.as_deref(), Some("seahelm-gpui-windows-x86_64-setup.exe"));
        assert_eq!(win_x64.asset_size, Some(13230894));
        assert_eq!(
            win_x64.sha256.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );

        let win_arm = parse_release_json(sample, "windows", "aarch64").unwrap();
        assert_eq!(win_arm.asset_name.as_deref(), Some("seahelm-gpui-windows-arm64-setup.exe"));
        assert_eq!(win_arm.sha256, None);

        let linux = parse_release_json(sample, "linux", "x86_64").unwrap();
        assert_eq!(linux.asset_name.as_deref(), Some("seahelm-gpui-linux-x86_64.tar.gz"));
        assert_eq!(linux.asset_size, Some(22682088));

        // Unsupported arch still parses release info cleanly, just with no asset.
        let other = parse_release_json(sample, "linux", "riscv64").unwrap();
        assert_eq!(other.version, "2.0.118");
        assert_eq!(other.download_url, None);
    }

    #[test]
    fn rejects_prereleases_and_drafts() {
        let pre = r#"{"tag_name": "v2.1.0-rc.1", "prerelease": true, "draft": false, "assets": []}"#;
        assert!(parse_release_json(pre, "windows", "x86_64").is_err());
        let draft = r#"{"tag_name": "v2.1.0", "prerelease": false, "draft": true, "assets": []}"#;
        assert!(parse_release_json(draft, "windows", "x86_64").is_err());
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn detects_cargo_dev_build_paths() {
        assert!(looks_like_dev_build(Path::new("/repo/clients/gpui/target/debug/seahelm-gpui")));
        assert!(looks_like_dev_build(Path::new("/repo/clients/gpui/target/release/seahelm-gpui")));
        assert!(looks_like_dev_build(Path::new("C:/repo/target/x86_64-pc-windows-msvc/release/seahelm-gpui.exe")));
        assert!(!looks_like_dev_build(Path::new("C:/Users/Test/AppData/Local/Programs/Seahelm GPUI/seahelm-gpui.exe")));
        assert!(!looks_like_dev_build(Path::new("/home/user/.local/share/seahelm-gpui/seahelm-gpui")));
    }

    #[test]
    fn escapes_powershell_paths_safely() {
        let script = windows_update_script(
            4242,
            Path::new(r"C:\Users\O'Brien\Temp\setup.exe"),
            Path::new(r"C:\Users\O'Brien\Programs\Seahelm GPUI"),
            Path::new(r"C:\Users\O'Brien\Temp\stage"),
            Path::new(r"C:\Users\O'Brien\Temp\apply.ps1"),
        );
        assert!(script.contains("$parentPid = 4242"));
        assert!(script.contains(r"'C:\Users\O''Brien\Programs\Seahelm GPUI'"));
        assert!(script.contains("/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CLOSEAPPLICATIONS"));
    }
}
