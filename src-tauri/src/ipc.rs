//! `#[tauri::command]` wrappers over [`crate::commands`].
//!
//! Deliberately dumb: unpack JSON arguments, obtain the managed state, call the
//! corresponding pure handler, return the envelope. Keeping the split means every
//! business rule stays testable without a Tauri runtime, and the argument
//! deserialisation — the one part that genuinely needs the IPC layer — fails
//! closed with `E_SCHEMA_INVALID` instead of panicking.

// Tauri's `#[command]` macro deserialises every argument by value, so the owned
// `String` parameters throughout this module are the framework's calling
// convention rather than a local choice — borrowing would require `serde` to
// hand out references it does not have.
#![allow(clippy::needless_pass_by_value)]

use bluetodo_core::ErrorCode;
use tauri::{AppHandle, Manager};

use crate::commands::{self, GeometryPayload, ImportPayload, ResizePayload, SavePayload};
use crate::protocol::Envelope;
use crate::state::SharedState;

/// Fetch the managed state, or report why it is missing.
fn shared(app: &AppHandle) -> Option<tauri::State<'_, SharedState>> {
    app.try_state::<SharedState>()
}

/// Fail closed when the state is absent.
fn no_state(id: &str) -> Envelope {
    Envelope::fail(id, ErrorCode::Io, "application state is not managed")
}

/// Map a deserialisation failure to a non-retryable schema error.
fn bad_payload(id: &str, error: serde_json::Error) -> Envelope {
    Envelope::fail(
        id,
        ErrorCode::SchemaInvalid,
        format!("malformed payload: {error}"),
    )
}

/// `state.bootstrap`: everything the front end needs on start-up.
#[tauri::command]
pub fn state_bootstrap(app: AppHandle) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state("bootstrap");
    };
    let (hotkey, topmost, compact) = state
        .lock()
        .map(|g| (g.hotkey_label.clone(), g.window.topmost, g.window.compact))
        .unwrap_or_default();
    commands::bootstrap(&state, &hotkey, topmost, compact)
}

/// `store.save`
#[tauri::command]
pub fn store_save(app: AppHandle, id: String, payload: serde_json::Value) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    match serde_json::from_value::<SavePayload>(payload) {
        Ok(payload) => commands::save(&state, &id, payload),
        Err(e) => bad_payload(&id, e),
    }
}

/// `store.tick`
#[tauri::command]
pub fn store_tick(app: AppHandle, id: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::tick(&state, &id)
}

/// `state.status`
#[tauri::command]
pub fn state_status(app: AppHandle, id: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::status(&state, &id)
}

/// `state.export`
#[tauri::command]
pub fn state_export(app: AppHandle, id: String, path: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::export(&state, &id, &path)
}

/// `state.import`
#[tauri::command]
pub fn state_import(app: AppHandle, id: String, path: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::import(&state, &id, &path)
}

/// `media.import`
#[tauri::command]
pub fn media_import(app: AppHandle, id: String, payload: serde_json::Value) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    match serde_json::from_value::<ImportPayload>(payload) {
        Ok(payload) => commands::import_image(&state, &id, payload),
        Err(e) => bad_payload(&id, e),
    }
}

/// `media.paste`
#[tauri::command]
pub fn media_paste(app: AppHandle, id: String, payload: serde_json::Value) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    match serde_json::from_value::<ImportPayload>(payload) {
        Ok(payload) => commands::paste_image(&state, &id, payload),
        Err(e) => bad_payload(&id, e),
    }
}

/// `media.delete`
#[tauri::command]
pub fn media_delete(app: AppHandle, id: String, name: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::delete_image(&state, &id, &name)
}

/// `media.prune`
#[tauri::command]
pub fn media_prune(app: AppHandle, id: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::prune_images(&state, &id)
}

/// `media.resolve`
#[tauri::command]
pub fn media_resolve(app: AppHandle, id: String, name: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::resolve_image(&state, &id, &name)
}

/// `window.beginResize`
#[tauri::command]
pub fn window_begin_resize(app: AppHandle, id: String, payload: serde_json::Value) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    match serde_json::from_value::<ResizePayload>(payload) {
        Ok(payload) => commands::begin_resize(&app, &state, &id, payload),
        Err(e) => bad_payload(&id, e),
    }
}

/// `window.beginDrag`
#[tauri::command]
pub fn window_begin_drag(app: AppHandle, id: String) -> Envelope {
    commands::begin_drag(&app, &id)
}

/// `window.setGeometry`
#[tauri::command]
pub fn window_set_geometry(app: AppHandle, id: String, payload: serde_json::Value) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    match serde_json::from_value::<GeometryPayload>(payload) {
        Ok(payload) => commands::set_geometry(&app, &state, &id, payload),
        Err(e) => bad_payload(&id, e),
    }
}

/// `window.setCompact`
#[tauri::command]
pub fn window_set_compact(app: AppHandle, id: String, enable: bool, font_size: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::set_compact(&app, &state, &id, enable, &font_size)
}

/// `window.setTopMost`
#[tauri::command]
pub fn window_set_topmost(app: AppHandle, id: String, enable: bool) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::set_topmost(&app, &state, &id, enable)
}

/// `window.minimize`
#[tauri::command]
pub fn window_minimize(app: AppHandle, id: String) -> Envelope {
    commands::minimize(&app, &id)
}

/// `window.toggleLock`: flip the editing lock without going through the hotkey.
#[tauri::command]
pub fn window_toggle_lock(app: AppHandle, id: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    let locked = {
        let Ok(mut guard) = state.lock() else {
            return Envelope::fail(&id, ErrorCode::Io, "internal state lock was poisoned");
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
                guard.doc.locked
            }
            Err(e) => return Envelope::from_error(&id, &e),
        }
    };
    Envelope::ok(&id, serde_json::json!({ "locked": locked }))
}

/// `app.quit`
#[tauri::command]
pub fn app_quit(app: AppHandle, id: String) -> Envelope {
    commands::quit(&app, &id)
}

/// `app.openDataDir`
#[tauri::command]
pub fn app_open_data_dir(app: AppHandle, id: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::open_data_dir(&app, &state, &id)
}

/// `app.chooseDataDir`
#[tauri::command]
pub fn app_choose_data_dir(app: AppHandle, id: String, path: String) -> Envelope {
    let Some(state) = shared(&app) else {
        return no_state(&id);
    };
    commands::choose_data_dir(&state, &id, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_malformed_payload_maps_to_a_non_retryable_schema_error() {
        let err = serde_json::from_value::<SavePayload>(serde_json::json!({"nope": 1}))
            .expect_err("must reject");
        let env = bad_payload("r1", err);
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_SCHEMA_INVALID"));
        assert!(
            !env.retryable,
            "retrying an unparseable payload cannot help"
        );
        assert_eq!(env.id, "r1");
    }

    #[test]
    fn missing_state_is_reported_as_an_io_failure() {
        let env = no_state("r2");
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_IO"));
    }
}
