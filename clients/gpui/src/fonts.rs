//! The terminal font: this client's own setting
//! (`~/.config/seahelm/gpui.json`: `{"font_family": …, "font_size": …, "font_fallbacks": […]}`),
//! else the bundled JetBrains Mono at 13, paired with a platform CJK fallback
//! chain so DirectWrite on non-Chinese Windows locales never mixes Japanese
//! (`Yu Gothic` / `MS Gothic`) and Simplified Chinese (`Microsoft YaHei`)
//! glyphs across adjacent characters.

use std::sync::OnceLock;

use gpui::{App, Font, FontFallbacks, SharedString};
use serde::Deserialize;

#[derive(Default, Deserialize)]
struct Settings {
    font_family: Option<String>,
    font_size: Option<f32>,
    font_fallbacks: Option<Vec<String>>,
}

static FALLBACKS: OnceLock<Option<FontFallbacks>> = OnceLock::new();

fn settings() -> Settings {
    std::fs::read_to_string(crate::platform::config_dir().join("gpui.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn platform_candidates() -> &'static [&'static str] {
    if cfg!(windows) {
        &[
            "Sarasa Term SC",
            "Sarasa Mono SC",
            "Source Han Mono SC",
            "Noto Sans Mono CJK SC",
            "Microsoft YaHei",
            "Microsoft YaHei UI",
            "Noto Sans SC",
            "SimHei",
            "SimSun-ExtB",
        ]
    } else if cfg!(target_os = "macos") {
        &["PingFang SC"]
    } else {
        &[
            "Sarasa Term SC",
            "Noto Sans Mono CJK SC",
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "WenQuanYi Micro Hei",
        ]
    }
}

fn resolve_fallbacks(installed: &[String], configured: Option<&[String]>) -> Vec<String> {
    let find_installed = |want: &str| -> Option<String> {
        let want = want.trim();
        if want.is_empty() {
            return None;
        }
        installed
            .iter()
            .find(|have| have.eq_ignore_ascii_case(want))
            .cloned()
    };

    if let Some(custom) = configured {
        let list: Vec<String> = custom.iter().filter_map(|f| find_installed(f)).collect();
        if !list.is_empty() {
            return list;
        }
    }

    platform_candidates()
        .iter()
        .filter_map(|name| find_installed(name))
        .collect()
}

/// Resolve and cache installed CJK fallback fonts once the GPUI text system is
/// up. Filtering against installed families avoids DirectWrite errors for
/// optional fonts that are not on this machine.
pub fn init(cx: &App) {
    let _ = FALLBACKS.get_or_init(|| {
        let installed = cx.text_system().all_font_names();
        let cfg = settings();
        let list = resolve_fallbacks(&installed, cfg.font_fallbacks.as_deref());
        (!list.is_empty()).then(|| FontFallbacks::from_fonts(list))
    });
}

pub fn fallbacks() -> Option<FontFallbacks> {
    if let Some(cached) = FALLBACKS.get() {
        return cached.clone();
    }
    if cfg!(windows) {
        Some(FontFallbacks::from_fonts(vec![
            "Microsoft YaHei".into(),
            "Microsoft YaHei UI".into(),
        ]))
    } else {
        None
    }
}

/// A GPUI `Font` with this platform's CJK fallback chain attached.
pub fn font(family: impl Into<SharedString>) -> Font {
    Font {
        fallbacks: fallbacks(),
        ..gpui::font(family)
    }
}

pub fn terminal_family() -> String {
    settings()
        .font_family
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| crate::tokens::MONO.into())
}

pub fn terminal_size() -> f32 {
    settings()
        .font_size
        .filter(|s| (6.0..=72.0).contains(s))
        .unwrap_or(13.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_parse_and_default() {
        let s: Settings = serde_json::from_str(
            r#"{"font_family": "Sarasa Term SC", "font_size": 14, "font_fallbacks": ["Microsoft YaHei"]}"#,
        )
        .unwrap();
        assert_eq!(s.font_family.as_deref(), Some("Sarasa Term SC"));
        assert_eq!(s.font_size, Some(14.0));
        assert_eq!(
            s.font_fallbacks.as_deref(),
            Some(&["Microsoft YaHei".to_string()][..])
        );
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert!(empty.font_family.is_none());
        assert!(empty.font_fallbacks.is_none());
    }

    #[test]
    fn resolve_fallbacks_filters_to_installed_in_priority_order() {
        let installed = vec![
            "Segoe UI".to_string(),
            "Yu Gothic".to_string(),
            "Microsoft YaHei UI".to_string(),
            "Microsoft YaHei".to_string(),
            "SimSun-ExtB".to_string(),
        ];
        let resolved = resolve_fallbacks(&installed, None);
        if cfg!(windows) {
            assert_eq!(
                resolved,
                vec![
                    "Microsoft YaHei".to_string(),
                    "Microsoft YaHei UI".to_string(),
                    "SimSun-ExtB".to_string(),
                ]
            );
        }

        let custom = vec!["NonExistentFont".to_string(), "microsoft yahei ui".to_string()];
        assert_eq!(
            resolve_fallbacks(&installed, Some(&custom)),
            vec!["Microsoft YaHei UI".to_string()]
        );
    }
}
