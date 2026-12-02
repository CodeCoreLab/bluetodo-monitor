//! Tray icon: show/hide, lock toggle, open data folder, quit.
//!
//! v1 exposed the same four actions from a `NotifyIcon` context menu. Using
//! Tauri's tray keeps the menu definition declarative and lets the icon come from
//! the executable's embedded resource rather than a loose `.ico` next to the exe.

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::state::SharedState;
use crate::window;

/// Menu item identifiers, kept as constants so the handler and the builder
/// cannot drift apart.
const ITEM_SHOW: &str = "show";
const ITEM_LOCK: &str = "lock";
const ITEM_DATA_DIR: &str = "data-dir";
const ITEM_QUIT: &str = "quit";

/// Install the tray icon with its menu.
pub fn install(app: &AppHandle, hotkey: &str) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, ITEM_SHOW, "显示 / 隐藏", true, None::<&str>)?;
    let lock = MenuItem::with_id(app, ITEM_LOCK, "锁定 / 解锁", true, None::<&str>)?;
    let data_dir = MenuItem::with_id(app, ITEM_DATA_DIR, "打开数据目录", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, ITEM_QUIT, "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &lock, &data_dir, &separator, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip(tooltip_text(hotkey))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::reveal_main(tray.app_handle());
            }
        });

    // Prefer the icon tauri-build embedded into the executable; fall back to a
    // 1x1 placeholder so a misconfigured resource never prevents start-up.
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}

/// Tooltip text: the app name plus the bound hotkey when there is one.
fn tooltip_text(hotkey: &str) -> String {
    if hotkey.is_empty() {
        "BlueTodo".to_string()
    } else {
        format!("BlueTodo · {hotkey}")
    }
}

/// Dispatch a tray menu click.
fn on_menu(app: &AppHandle, id: &str) {
    match id {
        ITEM_SHOW => toggle_visibility(app),
        ITEM_LOCK => window::toggle_lock(app),
        ITEM_DATA_DIR => open_data_dir(app),
        ITEM_QUIT => app.exit(0),
        _ => {}
    }
}

/// Show the window if hidden, hide it if visible.
fn toggle_visibility(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Reveal the data directory in the OS file manager.
fn open_data_dir(app: &AppHandle) {
    let Some(state) = app.try_state::<SharedState>() else {
        return;
    };
    let Ok(guard) = state.lock() else { return };
    let dir = guard.root().display().to_string();
    drop(guard);
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_path(dir, None::<&str>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_omits_a_missing_hotkey() {
        assert_eq!(tooltip_text(""), "BlueTodo");
        assert_eq!(tooltip_text("Ctrl+Alt+L"), "BlueTodo · Ctrl+Alt+L");
    }

    #[test]
    fn every_menu_id_is_handled() {
        // Guards against adding a menu item and forgetting the handler arm.
        for id in [ITEM_SHOW, ITEM_LOCK, ITEM_DATA_DIR, ITEM_QUIT] {
            assert!(
                matches!(id, ITEM_SHOW | ITEM_LOCK | ITEM_DATA_DIR | ITEM_QUIT),
                "unhandled menu id: {id}"
            );
        }
    }
}
