//! The macOS menu bar, laid out as the macOS app's (`Sources/App/MenuBuilder.swift`):
//! Seahelm, File, Edit, View, Pane, Fleet, Window, Help. Every item is
//! something this client does today, and the key shown is the one bound to
//! its action (`workspace::bind_keys`, `bind_keys` here), so GPUI draws it.
//! Items the macOS app has and this client does not (Clean Orphan Sessions,
//! Fleet ▸ Status, Help ▸ Keyboard Shortcuts, Undo/Redo) are left out rather
//! than shown dead.
//!
//! Windows and Linux get none: the header's own buttons are their menu.

use gpui::{actions, App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};

use crate::text_input;
use crate::workspace::{
    ClosePane, CommandPalette, EqualizeSplit, NewWorktreeHere, NextWorktree, PrevWorktree, SplitDown, SplitRight,
    ToggleBrowser, ToggleFirstMate, ToggleSettings, ToggleSidebar, ZoomPane,
};

actions!(
    seahelm,
    [
        About,
        CheckForUpdates,
        PairRemoteClients,
        HideApp,
        HideOthers,
        ShowAll,
        Quit,
        AddProject,
        ShowFleet,
        ShowFiles,
        ShowSchedules,
        ToggleTheme,
        Minimize,
        ZoomWindow,
        OpenDocumentation,
        ReportIssue
    ]
);

const REPOSITORY: &str = "https://github.com/BetaYao/seahelm";

/// Installs the menu bar and the app-wide handlers. The window-level items
/// (Add Project, the side panel, theme, minimize, zoom, pairing)
/// are the workspace's, which has the window.
pub fn install(cx: &mut App) {
    if !crate::platform::MAC {
        return;
    }
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-u", CheckForUpdates, None),
        KeyBinding::new("cmd-o", AddProject, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &About, _| about());
    cx.on_action(|_: &CheckForUpdates, cx| check_for_updates(cx));
    cx.on_action(|_: &OpenDocumentation, cx| cx.open_url(REPOSITORY));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(&format!("{REPOSITORY}/issues/new")));
    cx.set_menus(menus());
}

fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Seahelm".into(),
            items: vec![
                MenuItem::action("About Seahelm", About),
                MenuItem::action("Check for Updates...", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings...", ToggleSettings),
                MenuItem::action("Pair Remote Clients...", PairRemoteClients),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Seahelm", HideApp),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Seahelm", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Worktree...", NewWorktreeHere),
                MenuItem::action("Add Project...", AddProject),
                MenuItem::separator(),
                MenuItem::action("Close Pane", ClosePane),
            ],
            disabled: false,
        },
        // The text fields' own actions: in a terminal, which takes ⌘C / ⌘V as
        // keys itself, a click on these goes to `TerminalView`'s handlers.
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Cut", text_input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", text_input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", text_input::Paste, OsAction::Paste),
                MenuItem::os_action("Select All", text_input::SelectAll, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Browser", ToggleBrowser),
                MenuItem::action("Fleet", ShowFleet),
                MenuItem::action("Files", ShowFiles),
                MenuItem::action("Schedules", ShowSchedules),
                MenuItem::separator(),
                MenuItem::action("Toggle Light/Dark", ToggleTheme),
                // macOS appends Enter Full Screen (⌃⌘F) to a menu named View
                // by itself; one of ours made two.
            ],
            disabled: false,
        },
        Menu {
            name: "Pane".into(),
            items: vec![
                MenuItem::action("Split Horizontally", SplitRight),
                MenuItem::action("Split Vertically", SplitDown),
                MenuItem::separator(),
                MenuItem::action("Zoom Pane", ZoomPane),
                MenuItem::action("Reset Split Sizes", EqualizeSplit),
                MenuItem::separator(),
                MenuItem::action("Close Pane", ClosePane),
            ],
            disabled: false,
        },
        Menu {
            name: "Fleet".into(),
            items: vec![
                MenuItem::action("Command Bar", CommandPalette),
                MenuItem::action("First Mate", ToggleFirstMate),
                MenuItem::separator(),
                MenuItem::action("Next Worktree", NextWorktree),
                MenuItem::action("Previous Worktree", PrevWorktree),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![MenuItem::action("Minimize", Minimize), MenuItem::action("Zoom", ZoomWindow)],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Seahelm Documentation", OpenDocumentation),
                MenuItem::action("Report an Issue...", ReportIssue),
            ],
            disabled: false,
        },
    ]
}

#[cfg(target_os = "macos")]
fn about() {
    crate::updater::show_about();
}

#[cfg(not(target_os = "macos"))]
fn about() {}

/// Sparkle's own check, with its window. Outside an app bundle (`cargo run`)
/// there is no Sparkle: the releases page instead.
#[cfg(target_os = "macos")]
pub fn check_for_updates(cx: &mut App) {
    if !crate::updater::check_for_updates() {
        cx.open_url(&format!("{REPOSITORY}/releases/latest"));
    }
}

#[cfg(not(target_os = "macos"))]
pub fn check_for_updates(cx: &mut App) {
    cx.open_url(&format!("{REPOSITORY}/releases/latest"));
}
