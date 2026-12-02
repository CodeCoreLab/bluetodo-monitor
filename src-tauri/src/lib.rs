//! Tauri 2 shell for BlueTodo.
//!
//! This crate is deliberately thin. Everything that can be got wrong — date
//! arithmetic, rollover, schema migration, atomic writes, path safety — lives in
//! `bluetodo_core` and is covered by `cargo test` with no window, no webview and
//! no display server. What is left here is the unavoidable platform glue:
//!
//! * window creation from the persisted logical geometry,
//! * one JSON-envelope IPC command surface (see [`protocol`]),
//! * a `btimg://` protocol that serves attachment bytes to the webview,
//! * tray icon, global lock hotkey, single-instance forwarding,
//! * `--selftest`, the headless smoke test CI runs against the shipped binary.
//!
//! Replacing the v1 WinForms + WebView2 host with Tauri 2 removes the 131-line
//! P/Invoke layer (`NativeMethods.cs`) and its hand-written `WM_NCHITTEST` edge
//! detection: `start_resize_dragging` / `start_dragging` are the platform's own
//! implementation of exactly that, and they respect DPI, snap layouts and
//! multi-monitor edges without any of our code.

#![deny(missing_docs)]
#![deny(clippy::all)]
#![warn(clippy::pedantic)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::items_after_statements)]
// Scheme names and macro names in these docs are deliberately unquoted.
#![allow(clippy::doc_markdown)]

pub mod commands;
pub mod ipc;
pub mod media_protocol;
pub mod protocol;
pub mod selftest;
pub mod state;
pub mod tray;
pub mod window;

use std::path::PathBuf;

use bluetodo_core::clock::{Clock, SystemClock};
// `try_state` / `app_handle` live on `Manager`, not on the concrete types.
use tauri::Manager;

pub use state::{AppState, SharedState};

/// Scheme used to serve attachment bytes to the webview.
///
/// v1 handed `file://` URLs to `<img src>`, which WebView2 only permitted because
/// the host enabled virtual file access — a setting that also exposed the whole
/// file system to any script able to construct a URL. A dedicated scheme with a
/// name whitelist is strictly narrower.
pub const IMAGE_SCHEME: &str = "btimg";

/// Default lock hotkey label, matching v1.
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+L";

/// Where the bundled web assets live.
const WEB_INDEX: &str = "index.html";

/// Resolve `%LOCALAPPDATA%\BlueTodo` without going through Tauri, so the headless
/// self-test can run before any app object exists.
pub fn default_data_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    state::resolve_data_dir(Some(&base))
}

/// Build the shared state for `root`.
pub fn build_state(root: &std::path::Path) -> bluetodo_core::Result<SharedState> {
    let clock: Box<dyn Clock> = Box::new(SystemClock);
    Ok(std::sync::Mutex::new(AppState::new(root, clock)?))
}

/// Run the desktop application, returning the process exit code.
///
/// Errors are printed rather than panicked: the release profile is
/// `panic = "abort"`, so a panic would exit silently with a Windows error dialog
/// instead of a legible message.
pub fn run() -> i32 {
    let root = default_data_root();
    let shared = match build_state(&root) {
        Ok(shared) => shared,
        Err(e) => {
            eprintln!("cannot open data directory {}: {e}", root.display());
            return 2;
        }
    };

    // Read the persisted geometry before the state moves into Tauri's manager:
    // the window builder needs it, and the builder runs before `setup`.
    let saved = shared.lock().map(|g| g.window.clone()).unwrap_or_default();

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // A second launch focuses the running instance instead of starting a
            // duplicate widget with its own copy of the store.
            window::reveal_main(app);
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        window::toggle_lock(app);
                    }
                })
                .build(),
        )
        .manage(shared)
        .invoke_handler(tauri::generate_handler![
            ipc::state_bootstrap,
            ipc::store_save,
            ipc::store_tick,
            ipc::state_status,
            ipc::state_export,
            ipc::state_import,
            ipc::media_import,
            ipc::media_paste,
            ipc::media_delete,
            ipc::media_prune,
            ipc::media_resolve,
            ipc::window_begin_resize,
            ipc::window_begin_drag,
            ipc::window_set_geometry,
            ipc::window_set_compact,
            ipc::window_set_topmost,
            ipc::window_minimize,
            ipc::window_toggle_lock,
            ipc::app_quit,
            ipc::app_open_data_dir,
            ipc::app_choose_data_dir,
        ])
        .register_uri_scheme_protocol(IMAGE_SCHEME, |ctx, request| {
            media_protocol::handle(ctx.app_handle(), request.uri())
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let window = window::create(&handle, &saved)?;
            let hotkey = window::register_hotkey(&handle, DEFAULT_HOTKEY);
            tray::install(&handle, &hotkey)?;

            // Publish the label actually bound so `bootstrap` can report it; an
            // empty string means the hotkey was unavailable and the UI hides the
            // hint rather than advertising a shortcut that does nothing.
            if let Some(state) = handle.try_state::<SharedState>() {
                if let Ok(mut guard) = state.lock() {
                    guard.hotkey_label = hotkey;
                }
            }

            window.show()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let to_tray = window
                    .app_handle()
                    .try_state::<SharedState>()
                    .and_then(|s| s.lock().ok().map(|g| g.doc.close_action != "exit"))
                    .unwrap_or(true);
                if to_tray {
                    // v1 minimised to the tray on close; keep that so an
                    // accidental click does not dismiss the widget.
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!());

    match result {
        Ok(app) => {
            app.run(|_app, _event| {});
            0
        }
        Err(e) => {
            eprintln!("failed to start BlueTodo: {e}");
            3
        }
    }
}

/// Nothing left to do after the event loop returns: every accepted save is
/// already on disk and verified, and geometry is written eagerly per change.
const _: &str = WEB_INDEX;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_root_honours_the_env_override() {
        let dir = tempfile::tempdir().expect("tempdir");
        let custom = dir.path().join("D").join("BlueTodo");
        std::env::set_var("BLUETODO_DATA_DIR", &custom);
        let resolved = default_data_root();
        std::env::remove_var("BLUETODO_DATA_DIR");
        assert_eq!(resolved, custom);
    }

    #[test]
    fn state_builds_with_the_images_directory_in_place() {
        let dir = tempfile::tempdir().expect("tempdir");
        let shared = build_state(dir.path()).expect("state");
        let guard = shared.lock().expect("lock");
        assert!(guard.images_dir().is_dir());
    }
}
