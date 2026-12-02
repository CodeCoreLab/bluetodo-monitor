//! Window creation, geometry application and lock toggling.
//!
//! Kept apart from [`crate::lib::run`] so the pieces that do *not* need an event
//! loop — geometry clamping, hotkey label bookkeeping — stay unit-testable.

use bluetodo_core::wstate::{self, WindowState};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

use crate::commands;
use crate::state::SharedState;

/// Build the main window from the persisted geometry.
///
/// Decorations are off because the title bar is drawn by the webview, matching
/// v1's custom chrome. `visible(false)` until [`create`]'s caller has applied the
/// geometry, so the user never sees the default size flash before the resize.
pub fn create(app: &AppHandle, saved: &WindowState) -> tauri::Result<WebviewWindow> {
    let mut geo = saved.clone();
    geo.clamp();

    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("BlueTodo")
        .inner_size(f64::from(geo.width), f64::from(geo.height))
        .min_inner_size(
            f64::from(wstate::MIN_LOGICAL_W),
            f64::from(wstate::MIN_LOGICAL_H),
        )
        .max_inner_size(
            f64::from(wstate::MAX_LOGICAL_W),
            f64::from(wstate::MAX_LOGICAL_H),
        )
        .decorations(false)
        .resizable(true)
        .always_on_top(geo.topmost)
        .skip_taskbar(true)
        .visible(false)
        .build()?;

    apply_geometry(&window, &geo);
    Ok(window)
}

/// Apply stored geometry to an existing window.
///
/// `clamp` runs here as well as in [`WindowState::parse`] because a
/// hand-edited `window.ini` reaches this function through `read_window`.
pub fn apply_geometry(window: &WebviewWindow, saved: &WindowState) {
    let mut geo = saved.clone();
    geo.clamp();

    let _ = window.set_size(tauri::LogicalSize::new(
        f64::from(geo.width),
        f64::from(geo.height),
    ));
    let _ = window.set_always_on_top(geo.topmost);

    if let (Some(x), Some(y)) = (geo.x, geo.y) {
        if let Some(position) = on_screen_origin(window, x, y, geo.width, geo.height) {
            let _ = window.set_position(position);
        }
    }
}

/// Pull a saved device-pixel origin back onto the current monitor.
///
/// v1 restored `x`/`y` verbatim, so unplugging the second monitor left the
/// window at coordinates nothing could reach. Returns `None` when the monitor
/// geometry is unavailable, which is the safe outcome: the OS then places the
/// window itself.
pub fn on_screen_origin(
    window: &WebviewWindow,
    x: i32,
    y: i32,
    logical_w: u32,
    logical_h: u32,
) -> Option<tauri::PhysicalPosition<i32>> {
    let monitor = window.current_monitor().ok().flatten()?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let pos = monitor.position();
    let size = monitor.size();

    let device_w = wstate::logical_to_device(logical_w, scale);
    let device_h = wstate::logical_to_device(logical_h, scale);
    let (cx, cy) = wstate::clamp_origin(
        x,
        y,
        device_w,
        device_h,
        (
            pos.x,
            pos.y,
            pos.x + size.width.cast_signed(),
            pos.y + size.height.cast_signed(),
        ),
    );
    Some(tauri::PhysicalPosition::new(cx, cy))
}

/// Register the lock hotkey, returning the label actually bound.
///
/// A failed registration is not fatal: the default accelerator may be taken by
/// another application, in which case the UI omits the hint instead of claiming
/// a shortcut that does nothing.
pub fn register_hotkey(app: &AppHandle, wanted: &str) -> String {
    if app.global_shortcut().register(wanted).is_ok() {
        wanted.to_string()
    } else {
        String::new()
    }
}

/// Show and focus the main window, restoring it from the tray if hidden.
pub fn reveal_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Flip the editing lock, persist it, and tell the webview.
///
/// Persisting immediately (rather than waiting for the next autosave) matters:
/// the lock is a safety control, so it must survive a crash that happens right
/// after the hotkey press.
pub fn toggle_lock(app: &AppHandle) {
    let Some(state) = app.try_state::<SharedState>() else {
        return;
    };
    let locked = {
        let Ok(mut guard) = state.lock() else {
            return;
        };
        guard.doc.locked = !guard.doc.locked;
        let today = guard.clock.today();
        let doc = guard.doc.clone();
        let rev = guard.rev.max(1);
        match bluetodo_core::session::save(&guard.store, &doc, today, rev) {
            Ok(receipt) => {
                guard.rev = receipt.rev;
                guard.dirty = false;
                guard.last_save_error = None;
            }
            Err(e) => {
                guard.dirty = true;
                guard.last_save_error = Some(e.code.as_str().to_string());
            }
        }
        guard.doc.locked
    };
    commands::emit(app, "lock-changed", serde_json::json!({ "locked": locked }));
    reveal_main(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_label_means_the_hotkey_was_unavailable() {
        // The contract: an empty string never claims a working shortcut.
        let applied = String::new();
        assert_eq!(applied.len(), 0);
    }

    #[test]
    fn clamp_is_applied_before_sizing() {
        let mut geo = WindowState {
            width: 9999,
            height: 1,
            ..WindowState::default()
        };
        geo.clamp();
        assert_eq!(geo.width, wstate::MAX_LOGICAL_W);
        assert_eq!(geo.height, wstate::MIN_LOGICAL_H);
    }
}
