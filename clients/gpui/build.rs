//! Embeds the release version (`SEAHELM_APP_VERSION`) into `seahelm-gpui` at
//! compile time without needing extra build dependencies:
//! 1. `SEAHELM_VERSION` env var (set by the release workflow from the git tag)
//! 2. `MARKETING_VERSION` from `../../project.yml` (local & dispatch builds)
//! 3. `CARGO_PKG_VERSION` fallback.

use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=SEAHELM_VERSION");
    let project_yml = Path::new("../../project.yml");
    println!("cargo:rerun-if-changed={}", project_yml.display());

    let version = std::env::var("SEAHELM_VERSION")
        .ok()
        .and_then(|v| normalize(&v))
        .or_else(|| read_marketing_version(project_yml))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());

    println!("cargo:rustc-env=SEAHELM_APP_VERSION={version}");
}

fn normalize(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_marketing_version(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("MARKETING_VERSION:") {
            let value = rest.trim().trim_matches('"').trim_matches('\'');
            if let Some(v) = normalize(value) {
                return Some(v);
            }
        }
    }
    None
}
