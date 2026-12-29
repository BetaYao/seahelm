//! Settings, in the main area (the sidebar header's gear), laid out like the
//! macOS app's Settings window: pages in a column on the left
//! (`SettingsSection`), the page on the right. This file holds the pages
//! that are seahelm-core's (`config.json`, `user_config`, the same keys the
//! macOS app writes, so the two agree); Telegram and Pairing are
//! seahelm-gateway's (`gateway_page`).
//!
//! - General: `agent_yolo` (agents seahelm starts run without permission
//!   prompts), `seahelm-core install-hooks` again (it also runs at launch),
//!   and application updates (Sparkle on macOS app bundles; in-app check,
//!   download, verification and install on Windows/Linux).
//! - First Mate: `autopilot_enabled`. The core re-reads it and starts or
//!   stops First Mate on its own.

use gpui::{div, prelude::*, px, relative, ClickEvent, Context, Entity, EventEmitter, FontWeight, Subscription, Window};
use serde_json::json;

use crate::core_client;
use crate::gateway_page::{button, card, muted, section_head};
use crate::notify;
use crate::platform;
use crate::theme::{self, ThemeMode};
use crate::tokens::{self, SYSTEM};
use crate::updater::{self, UpdateController, UpdateState};
use crate::user_config;

/// Emitted when the user picks a new appearance in Settings ▸ General.
pub struct ThemeChanged;

/// The pages of Settings, in the order the macOS app lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    FirstMate,
    Telegram,
    Pairing,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 4] = [Self::General, Self::FirstMate, Self::Telegram, Self::Pairing];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::FirstMate => "First Mate",
            Self::Telegram => "Telegram",
            Self::Pairing => "Pairing",
        }
    }

    /// The nav glyph (Lucide, for the macOS app's SF Symbol).
    pub fn icon(self) -> &'static str {
        match self {
            Self::General => "settings",
            Self::FirstMate => "ship-wheel",
            Self::Telegram => "send",
            Self::Pairing => "qr-code",
        }
    }

    /// Telegram and Pairing are seahelm-gateway's page.
    pub fn is_gateway(self) -> bool {
        matches!(self, Self::Telegram | Self::Pairing)
    }
}

pub struct SettingsPage {
    section: SettingsSection,
    theme_mode: ThemeMode,
    first_mate: bool,
    yolo: bool,
    updater: Entity<UpdateController>,
    _updater_sub: Subscription,
    /// The last thing done here, and whether it went well.
    note: Option<(String, bool)>,
    busy: bool,
}

impl EventEmitter<ThemeChanged> for SettingsPage {}

impl SettingsPage {
    pub fn new(updater: Entity<UpdateController>, cx: &mut Context<Self>) -> Self {
        let updater_sub = cx.subscribe(&updater, |_, _, _: &updater::StateChanged, cx| cx.notify());
        let mut p = Self {
            section: SettingsSection::General,
            theme_mode: ThemeMode::System,
            first_mate: false,
            yolo: false,
            updater,
            _updater_sub: updater_sub,
            note: None,
            busy: false,
        };
        p.reload(cx);
        p
    }

    /// Which of this file's pages to show (General or First Mate).
    pub fn set_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.section != section {
            self.section = section;
            self.note = None;
            cx.notify();
        }
    }

    /// From the file again: the macOS app may have changed it meanwhile.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.theme_mode = theme::read_mode();
        self.first_mate = user_config::flag("autopilot_enabled");
        self.yolo = user_config::flag("agent_yolo");
        self.updater.update(cx, |u, cx| u.reload_prefs(cx));
    }

    pub fn sync_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.theme_mode != mode {
            self.theme_mode = mode;
            cx.notify();
        }
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        match user_config::set("theme_mode", json!(mode.as_str())) {
            Ok(()) => {
                self.theme_mode = mode;
                theme::apply_mode(mode, theme::appearance_is_dark(cx.window_appearance()));
                notify::log("theme", json!({"mode": mode.as_str(), "dark": theme::is_dark()}));
                self.note = None;
                cx.emit(ThemeChanged);
                window.refresh();
                cx.notify();
            }
            Err(e) => {
                self.note = Some((format!("Not saved: {e}"), false));
                cx.notify();
            }
        }
    }

    fn appearance_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let current = self.theme_mode;
        let choice = |id: &'static str, mode: ThemeMode, label: &'static str| {
            button(id, label, current == mode, false).on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                p.set_theme_mode(mode, window, cx);
            }))
        };
        card()
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child("Appearance"))
            .child(muted("Choose light or dark, or follow the system appearance."))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.))
                    .child(choice("settings-theme-system", ThemeMode::System, "System"))
                    .child(choice("settings-theme-light", ThemeMode::Light, "Light"))
                    .child(choice("settings-theme-dark", ThemeMode::Dark, "Dark")),
            )
    }

    fn set(&mut self, key: &'static str, on: bool, done: &str, cx: &mut Context<Self>) {
        match user_config::set(key, json!(on)) {
            Ok(()) => self.note = Some((done.to_string(), true)),
            Err(e) => self.note = Some((format!("Not saved: {e}"), false)),
        }
        self.reload(cx);
        cx.notify();
    }

    fn toggle_first_mate(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let on = !self.first_mate;
        self.set("autopilot_enabled", on, if on { "First Mate will start in a moment." } else { "First Mate will stop in a moment." }, cx);
    }

    fn toggle_yolo(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let on = !self.yolo;
        self.set("agent_yolo", on, "Applies to the next agent seahelm starts.", cx);
    }

    fn toggle_auto_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let on = !self.updater.read(cx).auto_check();
        let res = self.updater.update(cx, |u, cx| u.set_auto_check(on, cx));
        self.note = Some(match res {
            Ok(()) => (
                if on {
                    "Seahelm will check for updates automatically."
                } else {
                    "Automatic update checks turned off."
                }
                .to_string(),
                true,
            ),
            Err(e) => (format!("Not saved: {e}"), false),
        });
        cx.notify();
    }

    fn check_for_updates(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if platform::MAC {
            crate::app_menu::check_for_updates(cx);
        } else {
            self.updater.update(cx, |u, cx| u.check_now(cx));
        }
    }

    fn download_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.updater.update(cx, |u, cx| u.download_update(cx));
    }

    fn install_and_restart(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.updater.update(cx, |u, cx| u.install_and_restart(cx));
    }

    fn skip_update(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.updater.update(cx, |u, cx| u.skip_version(cx));
    }

    fn install_hooks(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { core_client::install_hooks() }).await;
            let _ = this.update(cx, |p, cx| {
                p.busy = false;
                p.note = Some(match r {
                    Ok(said) => (said, true),
                    Err(e) => (format!("install-hooks failed: {e}"), false),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn updates_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let current = updater::current_version();
        if platform::MAC {
            return card()
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child("Updates"))
                .child(muted(&format!(
                    "Current version v{current}. Check for a newer Seahelm release (Sparkle on macOS app bundles, or the GitHub releases page otherwise)."
                )))
                .child(
                    div().flex().flex_row().child(
                        button("settings-updates", "Check for Updates…", false, false)
                            .on_click(cx.listener(Self::check_for_updates)),
                    ),
                );
        }

        let auto_on = self.updater.read(cx).auto_check();
        let state = self.updater.read(cx).state().clone();
        let toggle_status = if auto_on {
            (tokens::running(), "Checks automatically".to_string())
        } else {
            (tokens::idle(), "Manual checks only".to_string())
        };

        let mut c = card().child(section_head(
            "Updates",
            &format!("Current version v{current}. Checks GitHub Releases and installs updates in-app."),
            auto_on,
            toggle_status,
            cx.listener(Self::toggle_auto_update),
            "settings-auto-update",
        ));

        match state {
            UpdateState::Idle => {
                c = c.child(
                    div().flex().flex_row().gap(px(8.)).child(
                        button("settings-updates-check", "Check for Updates", false, false)
                            .on_click(cx.listener(Self::check_for_updates)),
                    ),
                );
            }
            UpdateState::Checking => {
                c = c.child(
                    div().flex().flex_row().gap(px(8.)).child(
                        button("settings-updates-checking", "Checking…", false, true),
                    ),
                );
            }
            UpdateState::UpToDate { latest } => {
                c = c
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens::running())
                            .child(format!("You're up to date (v{latest}).")),
                    )
                    .child(
                        div().flex().flex_row().gap(px(8.)).child(
                            button("settings-updates-recheck", "Check Again", false, false)
                                .on_click(cx.listener(Self::check_for_updates)),
                        ),
                    );
            }
            UpdateState::Available(r) => {
                let size_hint = r
                    .asset_size
                    .map(|s| format!(" ({})", updater::format_bytes(s)))
                    .unwrap_or_default();
                let url = r.html_url.clone();
                let has_package = r.download_url.is_some();
                let mut actions = div().flex().flex_row().gap(px(8.));
                if has_package {
                    actions = actions
                        .child(
                            button("settings-updates-download", "Download Update", true, false)
                                .on_click(cx.listener(Self::download_update)),
                        )
                        .child(
                            button("settings-updates-notes", "Release Notes", false, false).on_click(
                                cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.open_url(&url);
                                }),
                            ),
                        );
                } else {
                    actions = actions.child(
                        button("settings-updates-open", "Open Releases Page", true, false).on_click(
                            cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.open_url(&url);
                            }),
                        ),
                    );
                }
                c = c
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens::accent())
                            .child(format!("Version v{} is available{size_hint}.", r.version)),
                    )
                    .child(actions);
            }
            UpdateState::Downloading { release, downloaded, total } => {
                let (label, frac) = match total.filter(|&t| t > 0) {
                    Some(t) => {
                        let f = (downloaded as f32 / t as f32).clamp(0.0, 1.0);
                        let pct = (f * 100.0).round() as u32;
                        (
                            format!(
                                "Downloading v{}… {pct}% ({} / {})",
                                release.version,
                                updater::format_bytes(downloaded),
                                updater::format_bytes(t)
                            ),
                            Some(f),
                        )
                    }
                    None => (
                        format!("Downloading v{}… {}", release.version, updater::format_bytes(downloaded)),
                        None,
                    ),
                };
                c = c.child(div().text_size(px(11.5)).text_color(tokens::accent()).child(label));
                if let Some(f) = frac {
                    c = c.child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded(px(3.))
                            .bg(tokens::hairline())
                            .child(div().h_full().w(relative(f)).rounded(px(3.)).bg(tokens::accent())),
                    );
                }
            }
            UpdateState::Verifying(r) => {
                c = c.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(tokens::accent())
                        .child(format!("Verifying v{}…", r.version)),
                );
            }
            UpdateState::ReadyToInstall { release, .. } => {
                c = c
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens::running())
                            .child(format!("Version v{} is downloaded and verified.", release.version)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(
                                button("settings-updates-restart", "Restart & Update", true, false)
                                    .on_click(cx.listener(Self::install_and_restart)),
                            )
                            .child(
                                button("settings-updates-skip", "Skip", false, false)
                                    .on_click(cx.listener(Self::skip_update)),
                            ),
                    );
            }
            UpdateState::Installing(r) => {
                c = c
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens::accent())
                            .child(format!("Installing v{}…", r.version)),
                    )
                    .child(
                        div().flex().flex_row().child(
                            button("settings-updates-installing", "Restarting…", true, true),
                        ),
                    );
            }
            UpdateState::Failed { message, retry, html_url } => {
                let mut actions = div().flex().flex_row().gap(px(8.));
                if retry.is_some() {
                    actions = actions.child(
                        button("settings-updates-retry", "Retry", true, false)
                            .on_click(cx.listener(Self::download_update)),
                    );
                } else {
                    actions = actions.child(
                        button("settings-updates-try-again", "Try Again", true, false)
                            .on_click(cx.listener(Self::check_for_updates)),
                    );
                }
                if let Some(url) = html_url {
                    actions = actions.child(
                        button("settings-updates-releases", "Open Releases Page", false, false).on_click(
                            cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.open_url(&url);
                            }),
                        ),
                    );
                }
                c = c
                    .child(div().text_size(px(11.5)).text_color(tokens::danger()).child(message))
                    .child(actions);
            }
        }

        c
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = |on: bool, yes: &str, no: &str| if on { (tokens::running(), yes.to_string()) } else { (tokens::idle(), no.to_string()) };
        let mut column = div()
            .w_full()
            .max_w(px(680.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .px(px(28.))
            .py(px(24.))
            .font_family(SYSTEM)
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child(self.section.title()))
            .child(muted("Kept in ~/.config/seahelm/config.json with the macOS app's settings; seahelm-core reads them as it goes."));
        column = match self.section {
            SettingsSection::FirstMate => column.child(card().child(section_head(
                "First Mate",
                "The agent that watches the fleet, answers what it may, and asks you the rest (its cards appear beside the worktrees).",
                self.first_mate,
                state(self.first_mate, "On", "Off"),
                cx.listener(Self::toggle_first_mate),
                "settings-first-mate",
            ))),
            _ => column
                .child(self.appearance_card(cx))
                .child(card().child(section_head(
                    "Skip permission prompts",
                    "For agents seahelm starts itself: a new worktree's agent and a fork. Agents you start by hand are not affected.",
                    self.yolo,
                    state(self.yolo, "Agents start without prompts", "Agents ask before acting"),
                    cx.listener(Self::toggle_yolo),
                    "settings-yolo",
                )))
                .child(
                    card()
                        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(tokens::ink()).child("Agent hooks"))
                        .child(muted("Claude Code and Codex report to seahelm-core through hooks, installed at launch. Install them again after reinstalling an agent."))
                        .child(
                            div().flex().flex_row().child(
                                button("settings-hooks", if self.busy { "Installing…" } else { "Install hooks again" }, false, self.busy)
                                    .on_click(cx.listener(Self::install_hooks)),
                            ),
                        ),
                )
                .child(self.updates_card(cx)),
        };
        if let Some((text, ok)) = &self.note {
            column = column.child(div().text_size(px(11.5)).text_color(if *ok { tokens::running() } else { tokens::danger() }).child(text.clone()));
        }
        div()
            .id("settings-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(theme::rgb(theme::bg()))
            .flex()
            .flex_col()
            .items_start()
            .child(column)
    }
}
