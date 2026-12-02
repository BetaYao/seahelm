//! Sparkle entry point for the macOS app bundle. The updater lives in a small
//! Swift dylib so the Rust client stays portable and only the macOS package
//! needs Sparkle. The same dylib answers the menu's About and Check for
//! Updates, both AppKit's.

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
        let preferences = crate::user_config::read();
        let update = preferences.get("auto_update");
        let enabled = update
            .and_then(|v| v.get("enabled"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let interval_hours = update
            .and_then(|v| v.get("check_interval_hours"))
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(1)
            .clamp(1, i32::MAX as i64 / 3600) as i32;
        type StartUpdater = unsafe extern "C" fn(libc::c_int, libc::c_int);
        // SAFETY: the shipped dylib exports this exact C ABI symbol.
        unsafe {
            let start: StartUpdater = std::mem::transmute(sym);
            start(i32::from(enabled), interval_hours);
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
pub fn start() {}
