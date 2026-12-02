//! IPC command handlers.
//!
//! Each command is a thin adapter: validate the argument shape, delegate to
//! `bluetodo_core`, map the result into an [`Envelope`]. All business rules live
//! in the core crate so they stay testable without a window.
// Payload structs are moved from the IPC layer straight into `serde`, and the
// borrowed alternatives would force callers to keep the value alive for no gain.
#![allow(clippy::needless_pass_by_value)]

use std::path::Path;

use bluetodo_core::media;
use bluetodo_core::session;
use bluetodo_core::store::SaveReceipt;
use bluetodo_core::validate::{is_safe_image_name, is_valid_id};
use bluetodo_core::wstate::{self, WindowState};
use bluetodo_core::{Error, ErrorCode, State as DocState};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::protocol::{Envelope, HostCaps, HostEvent};
use crate::state::{AppState, SharedState};

/// Payload for `store.save`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavePayload {
    /// The full document as produced by the front end.
    pub state: serde_json::Value,
    /// Revision the front end believes it is writing.
    #[serde(default)]
    pub rev: u64,
}

/// Payload for `media.import`.
#[derive(Debug, Deserialize)]
pub struct ImportPayload {
    /// Absolute path chosen in a native dialog.
    pub path: String,
    /// Optional pixel width, 0 when unknown.
    #[serde(default)]
    pub w: u32,
    /// Optional pixel height, 0 when unknown.
    #[serde(default)]
    pub h: u32,
}

/// Payload for `window.resize`.
#[derive(Debug, Deserialize)]
pub struct ResizePayload {
    /// One of `n`, `s`, `e`, `w`, `nw`, `ne`, `sw`, `se`.
    pub dir: String,
}

/// Payload for `window.setGeometry`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometryPayload {
    /// Expanded width in logical pixels.
    pub width: u32,
    /// Expanded height in logical pixels.
    pub height: u32,
    /// Optional device-pixel origin.
    #[serde(default)]
    pub x: Option<i32>,
    /// Optional device-pixel origin.
    #[serde(default)]
    pub y: Option<i32>,
    /// Whether the window stays on top.
    #[serde(default)]
    pub topmost: Option<bool>,
}

/// Snapshot handed to the front end on start-up.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    /// Sanitised document.
    pub state: serde_json::Value,
    /// Host capabilities.
    pub caps: HostCaps,
    /// Data directory, shown in settings.
    pub data_dir: String,
    /// Active hotkey label, or empty when none could be registered.
    pub hotkey: String,
    /// Whether the window is currently on top.
    pub topmost: bool,
    /// Whether the window is currently compact.
    pub compact: bool,
    /// Recovery source: `primary`, `backup` or `backup2`.
    pub source: String,
    /// Number of field repairs applied while loading.
    pub repairs: usize,
    /// Whether the loaded document must be written back.
    pub needs_write_back: bool,
    /// Core version string.
    pub version: String,
}

/// Lock helper that turns a poisoned mutex into a typed error instead of a panic.
fn lock(state: &SharedState) -> Result<std::sync::MutexGuard<'_, AppState>, Error> {
    state
        .lock()
        .map_err(|_| Error::new(ErrorCode::Io, "internal state lock was poisoned"))
}

/// Serialise a document to JSON.
fn to_value(state: &DocState) -> Result<serde_json::Value, Error> {
    serde_json::to_value(state)
        .map_err(|e| Error::new(ErrorCode::SchemaInvalid, "cannot serialise state").with_source(e))
}

/// `state.bootstrap`: load from disk and return everything the front end needs.
pub fn bootstrap(state: &SharedState, hotkey: &str, topmost: bool, compact: bool) -> Envelope {
    let id = "bootstrap";
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let today = guard.clock.today();
    match session::load(&guard.store, today) {
        Ok(outcome) => {
            let mut doc = outcome.state;
            // Run the periodic pass immediately: opening the app after a gap is
            // exactly when goals need snapshotting and archiving needs to fire.
            let report = bluetodo_core::rollover::tick(&mut doc, today, guard.clock.now_ms());
            guard.doc = doc.clone();
            guard.rev = doc.state_rev.max(1);
            if outcome.needs_write_back || report.changed() {
                if let Err(e) = session::save(&guard.store, &doc, today, guard.rev) {
                    guard.dirty = true;
                    guard.last_save_error = Some(e.code.as_str().to_string());
                }
            }
            let payload = Bootstrap {
                state: match to_value(&doc) {
                    Ok(v) => v,
                    Err(e) => return Envelope::from_error(id, &e),
                },
                caps: HostCaps::default(),
                data_dir: guard.root().display().to_string(),
                hotkey: hotkey.to_string(),
                topmost,
                compact,
                source: outcome.source.as_str().to_string(),
                repairs: outcome.repairs,
                needs_write_back: outcome.needs_write_back,
                version: bluetodo_core::VERSION.to_string(),
            };
            match serde_json::to_value(payload) {
                Ok(v) => Envelope::ok(id, v),
                Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
            }
        }
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `store.save`: sanitise, persist, verify, and report the receipt.
///
/// The front end keeps its dirty flag until it sees `ok: true`, which is what
/// makes a failed write visible instead of silently losing the edit.
pub fn save(state: &SharedState, id: &str, payload: SavePayload) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let today = guard.clock.today();

    // `State` defaults every field, so serde alone accepts *any* JSON object and
    // would turn `{"nope":true}` into an empty document — wiping the user's
    // data on a client bug. Reject anything that is not document-shaped first.
    if !bluetodo_core::validate::is_document_shaped(&payload.state) {
        return Envelope::fail(
            id,
            ErrorCode::SchemaInvalid,
            "state payload is not a BlueTodo document",
        );
    }

    let doc: DocState = match serde_json::from_value(payload.state) {
        Ok(doc) => doc,
        Err(e) => {
            return Envelope::fail(
                id,
                ErrorCode::SchemaInvalid,
                format!("state payload is not a valid document: {e}"),
            );
        }
    };

    match session::save(&guard.store, &doc, today, payload.rev) {
        Ok(SaveReceipt {
            bytes,
            rev,
            backup_rotated,
        }) => {
            guard.doc = doc;
            guard.rev = rev;
            guard.dirty = false;
            guard.last_save_error = None;
            Envelope::ok(
                id,
                serde_json::json!({ "bytes": bytes, "rev": rev, "backupRotated": backup_rotated }),
            )
        }
        Err(e) => {
            // Keep the dirty flag set: the caller must retry, and the title bar
            // shows a persistent warning until it succeeds.
            guard.dirty = true;
            guard.last_save_error = Some(e.code.as_str().to_string());
            Envelope::from_error(id, &e)
        }
    }
}

/// `store.tick`: run the periodic rollover against the live document.
pub fn tick(state: &SharedState, id: &str) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let today = guard.clock.today();
    let now_ms = guard.clock.now_ms();
    let report = bluetodo_core::rollover::tick(&mut guard.doc, today, now_ms);
    if report.changed() {
        guard.rev += 1;
        if let Err(e) = session::save(&guard.store, &guard.doc, today, guard.rev) {
            guard.dirty = true;
            guard.last_save_error = Some(e.code.as_str().to_string());
        }
    }
    match to_value(&guard.doc) {
        Ok(doc) => Envelope::ok(
            id,
            serde_json::json!({
                "state": doc,
                "goalsRolled": report.goals_rolled,
                "tasksArchived": report.tasks_archived,
                "tasksPruned": report.tasks_pruned,
                "archivedIds": report.archived_ids,
                "dirty": guard.dirty,
            }),
        ),
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `media.import`: copy a user-chosen file into the images directory.
pub fn import_image(state: &SharedState, id: &str, payload: ImportPayload) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let images = guard.images_dir();
    match media::import_image(&images, Path::new(&payload.path), payload.w, payload.h) {
        Ok(image) => match serde_json::to_value(&image) {
            Ok(v) => Envelope::ok(id, v),
            Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
        },
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `media.paste`: store clipboard bytes (PNG) as an attachment.
///
/// `bytes` is base64 so the payload stays a single JSON string; the webview has
/// no direct file-system access, so this is the only way to get a pasted bitmap
/// onto disk.
pub fn paste_image(state: &SharedState, id: &str, payload: ImportPayload) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let images = guard.images_dir();
    let Ok(bytes) = std::fs::read(&payload.path) else {
        return Envelope::fail(id, ErrorCode::MediaNotFound, "pasted image file is missing");
    };
    match media::import_bytes(&images, &bytes, payload.w, payload.h) {
        Ok(image) => match serde_json::to_value(&image) {
            Ok(v) => Envelope::ok(id, v),
            Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
        },
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `media.delete`: remove one attachment by name.
pub fn delete_image(state: &SharedState, id: &str, name: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    match media::delete_image(&guard.images_dir(), name) {
        Ok(()) => Envelope::ok_empty(id),
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `media.prune`: delete attachments no longer referenced by the *server's*
/// copy of the document.
///
/// v1 trusted a CSV list supplied by the front end, so a renderer bug could
/// delete live images. Here the reference set is derived from the sanitised
/// document the host already holds.
pub fn prune_images(state: &SharedState, id: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let referenced = media::referenced_names(&guard.doc);
    match media::prune_orphans(&guard.images_dir(), &referenced) {
        Ok(report) => Envelope::ok(
            id,
            serde_json::json!({
                "removed": report.removed,
                "kept": report.kept,
                "failed": report.failed,
            }),
        ),
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `media.resolve`: map a bare file name to an absolute path, refusing traversal.
pub fn resolve_image(state: &SharedState, id: &str, name: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    if !is_safe_image_name(name) {
        return Envelope::fail(id, ErrorCode::MediaNameRejected, "unsafe image name");
    }
    match media::resolve_image(&guard.images_dir(), name) {
        Ok(path) => Envelope::ok(
            id,
            serde_json::json!({ "path": path.display().to_string() }),
        ),
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `window.beginResize`: start a native resize drag in `dir`.
pub fn begin_resize(
    app: &AppHandle,
    state: &SharedState,
    id: &str,
    payload: ResizePayload,
) -> Envelope {
    if !wstate::is_valid_resize_dir(&payload.dir) {
        return Envelope::fail(
            id,
            ErrorCode::WindowInvalid,
            format!("unknown resize direction: {}", payload.dir),
        );
    }
    let compact = lock(state).is_ok_and(|g| g.window.compact);
    // The compact bar is a fixed-height strip; vertical resize would break the
    // layout, so only horizontal handles are honoured there.
    if compact && !matches!(payload.dir.as_str(), "e" | "w") {
        return Envelope::ok_empty(id);
    }
    // `start_resize_dragging` lives on `Window`, not `WebviewWindow` — the
    // webview wrapper only forwards `start_dragging`. `Manager::get_window` is
    // gated behind the `unstable` feature, so reach the window through the
    // webview instead of enabling that feature for one call.
    let Some(webview_window) = app.get_webview_window("main") else {
        return Envelope::fail(id, ErrorCode::Io, "main window is not available");
    };
    let window: tauri::Window = webview_window.as_ref().window();
    let direction = match payload.dir.as_str() {
        "n" => tauri_runtime::ResizeDirection::North,
        "s" => tauri_runtime::ResizeDirection::South,
        "e" => tauri_runtime::ResizeDirection::East,
        "w" => tauri_runtime::ResizeDirection::West,
        "nw" => tauri_runtime::ResizeDirection::NorthWest,
        "ne" => tauri_runtime::ResizeDirection::NorthEast,
        "sw" => tauri_runtime::ResizeDirection::SouthWest,
        _ => tauri_runtime::ResizeDirection::SouthEast,
    };
    match window.start_resize_dragging(direction) {
        Ok(()) => Envelope::ok_empty(id),
        Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
    }
}

/// `window.beginDrag`: start a native move drag.
pub fn begin_drag(app: &AppHandle, id: &str) -> Envelope {
    let Some(window) = app.get_webview_window("main") else {
        return Envelope::fail(id, ErrorCode::Io, "main window is not available");
    };
    match window.start_dragging() {
        Ok(()) => Envelope::ok_empty(id),
        Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
    }
}

/// `window.setGeometry`: persist logical size and optional origin/topmost.
pub fn set_geometry(
    app: &AppHandle,
    state: &SharedState,
    id: &str,
    payload: GeometryPayload,
) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let mut next = guard.window.clone();
    next.width = payload.width;
    next.height = payload.height;
    if let Some(x) = payload.x {
        next.x = Some(x);
    }
    if let Some(y) = payload.y {
        next.y = Some(y);
    }
    if let Some(topmost) = payload.topmost {
        next.topmost = topmost;
    }
    next.clamp();

    if let Some(window) = app.get_webview_window("main") {
        let scale = window.scale_factor().unwrap_or(1.0);
        let width = wstate::logical_to_device(next.width, scale);
        let height = wstate::logical_to_device(next.height, scale);
        if let Err(e) = window.set_size(tauri::LogicalSize::new(
            f64::from(next.width),
            f64::from(next.height),
        )) {
            return Envelope::fail(id, ErrorCode::WindowInvalid, e.to_string());
        }
        let _ = (width, height);
        if let Err(e) = window.set_always_on_top(next.topmost) {
            return Envelope::fail(id, ErrorCode::WindowInvalid, e.to_string());
        }
    }
    guard.window = next.clone();
    guard.persist_window();
    Envelope::ok(
        id,
        serde_json::json!({ "width": next.width, "height": next.height, "topmost": next.topmost }),
    )
}

/// `window.setCompact`: collapse to the strip or restore the expanded size.
pub fn set_compact(
    app: &AppHandle,
    state: &SharedState,
    id: &str,
    enable: bool,
    font_size: &str,
) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let Some(window) = app.get_webview_window("main") else {
        return Envelope::fail(id, ErrorCode::Io, "main window is not available");
    };
    let scale = window.scale_factor().unwrap_or(1.0);

    if enable {
        // Remember the expanded height before collapsing so restoring is exact.
        if let Ok(size) = window.inner_size() {
            let logical = wstate::device_to_logical(size.height.cast_signed(), scale);
            if logical > wstate::COMPACT_H_XLARGE {
                guard.window.height = logical.max(wstate::MIN_LOGICAL_H);
            }
        }
        guard.window.compact = true;
        let height = WindowState::compact_height(font_size);
        if let Err(e) = window.set_size(tauri::LogicalSize::new(
            f64::from(guard.window.width),
            f64::from(height),
        )) {
            return Envelope::fail(id, ErrorCode::WindowInvalid, e.to_string());
        }
    } else {
        guard.window.compact = false;
        let (width, height) = (guard.window.width, guard.window.height);
        if let Err(e) =
            window.set_size(tauri::LogicalSize::new(f64::from(width), f64::from(height)))
        {
            return Envelope::fail(id, ErrorCode::WindowInvalid, e.to_string());
        }
    }
    guard.persist_window();
    Envelope::ok(id, serde_json::json!({ "compact": guard.window.compact }))
}

/// `window.setTopMost`.
pub fn set_topmost(app: &AppHandle, state: &SharedState, id: &str, enable: bool) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.set_always_on_top(enable) {
            return Envelope::fail(id, ErrorCode::WindowInvalid, e.to_string());
        }
    }
    guard.window.topmost = enable;
    guard.persist_window();
    Envelope::ok(id, serde_json::json!({ "topmost": enable }))
}

/// `window.minimize`: hide to the tray.
pub fn minimize(app: &AppHandle, id: &str) -> Envelope {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    Envelope::ok_empty(id)
}

/// `app.quit`.
pub fn quit(app: &AppHandle, id: &str) -> Envelope {
    if let Some(state) = app.try_state::<SharedState>() {
        if let Ok(guard) = state.lock() {
            guard.persist_window();
        }
    }
    app.exit(0);
    Envelope::ok_empty(id)
}

/// `app.openDataDir`: reveal the data folder in Explorer.
pub fn open_data_dir(app: &AppHandle, state: &SharedState, id: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let dir = guard.root().display().to_string();
    drop(guard);
    use tauri_plugin_opener::OpenerExt;
    match app.opener().open_path(dir, None::<&str>) {
        Ok(()) => Envelope::ok_empty(id),
        Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
    }
}

/// `app.chooseDataDir`: point the store at a new folder (takes effect on restart).
pub fn choose_data_dir(state: &SharedState, id: &str, path: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let target = Path::new(path);
    if let Err(e) = std::fs::create_dir_all(target) {
        return Envelope::fail(id, ErrorCode::Io, format!("cannot create {path}: {e}"));
    }
    let pointer = guard.root().parent().map_or_else(
        || guard.root().join("data_dir.txt"),
        |p| p.join("data_dir.txt"),
    );
    if let Some(parent) = pointer.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&pointer, path.as_bytes()) {
        Ok(()) => Envelope::ok(id, serde_json::json!({ "pending": path })),
        Err(e) => Envelope::fail(id, ErrorCode::Io, e.to_string()),
    }
}

/// `state.export`: write the document to a user-chosen path.
pub fn export(state: &SharedState, id: &str, path: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let json = match bluetodo_core::store::encode_state(&guard.doc) {
        Ok(json) => json,
        Err(e) => return Envelope::from_error(id, &e),
    };
    match std::fs::write(path, json.as_bytes()) {
        Ok(()) => Envelope::ok(id, serde_json::json!({ "bytes": json.len() })),
        Err(e) => Envelope::fail(id, ErrorCode::Io, format!("cannot write {path}: {e}")),
    }
}

/// `state.import`: load a backup file and replace the live document.
pub fn import(state: &SharedState, id: &str, path: &str) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Envelope::fail(id, ErrorCode::StoreRead, format!("cannot read {path}"));
    };
    let today = guard.clock.today();
    match bluetodo_core::migrate::migrate(&text, today) {
        Ok((doc, report)) => {
            guard.rev += 1;
            match session::save(&guard.store, &doc, today, guard.rev) {
                Ok(receipt) => {
                    guard.doc = doc.clone();
                    guard.dirty = false;
                    match to_value(&doc) {
                        Ok(value) => Envelope::ok(
                            id,
                            serde_json::json!({
                                "state": value,
                                "bytes": receipt.bytes,
                                "repairs": report.repairs,
                            }),
                        ),
                        Err(e) => Envelope::from_error(id, &e),
                    }
                }
                Err(e) => Envelope::from_error(id, &e),
            }
        }
        Err(e) => Envelope::from_error(id, &e),
    }
}

/// `state.status`: report save health so the UI can show a persistent warning.
pub fn status(state: &SharedState, id: &str) -> Envelope {
    let guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    Envelope::ok(
        id,
        serde_json::json!({
            "rev": guard.rev,
            "dirty": guard.dirty,
            "lastSaveError": guard.last_save_error,
            "dataDir": guard.root().display().to_string(),
        }),
    )
}

/// Emit a host event to the webview.
pub fn emit(app: &AppHandle, event: &str, data: serde_json::Value) {
    let payload = HostEvent::new(event, data);
    let _ = app.emit("bluetodo://host-event", payload);
}

/// `window.setGeometry` without a window handle.
///
/// Used by the headless self-test: the persistence half is identical to
/// [`set_geometry`], only the winit calls are skipped. Keeping the two in sync is
/// the point — the self-test covers the clamping and the `window.ini` roundtrip
/// that a real run would exercise, without needing a display server.
pub fn set_geometry_selftest(state: &SharedState, id: &str, payload: GeometryPayload) -> Envelope {
    let mut guard = match lock(state) {
        Ok(g) => g,
        Err(e) => return Envelope::from_error(id, &e),
    };
    let mut next = guard.window.clone();
    next.width = payload.width;
    next.height = payload.height;
    if let Some(x) = payload.x {
        next.x = Some(x);
    }
    if let Some(y) = payload.y {
        next.y = Some(y);
    }
    if let Some(topmost) = payload.topmost {
        next.topmost = topmost;
    }
    next.clamp();
    guard.window = next.clone();
    guard.persist_window();
    Envelope::ok(
        id,
        serde_json::json!({ "width": next.width, "height": next.height, "topmost": next.topmost }),
    )
}

/// Validate an id before it is used in a reply payload.
pub fn require_id(id: &str) -> Result<(), Error> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(Error::new(ErrorCode::SchemaInvalid, "malformed request id"))
    }
}

/// Test-only helpers shared with the self-test harness.
#[cfg(test)]
pub mod testkit {
    use super::*;
    use crate::state::resolve_data_dir;
    use bluetodo_core::clock::FixedClock;
    use bluetodo_core::date::CivilDate;

    /// Build a shared state rooted at a temporary directory.
    ///
    /// # Panics
    ///
    /// Panics if the fixed test date fails to parse or the store cannot be
    /// created at `dir`; both mean the test harness itself is broken.
    pub fn state_at(dir: &Path) -> SharedState {
        let clock = Box::new(FixedClock::at(
            CivilDate::parse("2026-12-02").expect("date"),
        ));
        std::sync::Mutex::new(AppState::new(dir, clock).expect("state"))
    }

    /// Resolve the default data directory without touching the process env.
    pub fn default_dir(base: &Path) -> std::path::PathBuf {
        std::env::remove_var("BLUETODO_DATA_DIR");
        resolve_data_dir(Some(base))
    }
}

#[cfg(test)]
// `DocState`/`State` carry many fields; fixtures read better as `default()` plus
// the handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::testkit::state_at;
    use super::*;
    use bluetodo_core::model::{Task, SCHEMA_VERSION};

    fn sample_doc() -> DocState {
        let mut doc = DocState::default();
        doc.tasks = vec![Task {
            id: "t1".into(),
            title: "写方案".into(),
            done: false,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: String::new(),
            created_at: 1,
            done_at: 0,
            archived: false,
            archived_at: None,
        }];
        doc
    }

    #[test]
    fn bootstrap_returns_a_document_and_caps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let env = bootstrap(&state, "Ctrl+Alt+L", true, false);
        assert!(env.ok, "{env:?}");
        let data = env.data.expect("data");
        assert_eq!(data["version"], bluetodo_core::VERSION);
        assert_eq!(data["caps"]["minW"], 340);
        assert_eq!(data["hotkey"], "Ctrl+Alt+L");
    }

    #[test]
    fn save_reports_a_receipt_with_byte_count() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        bootstrap(&state, "", true, false);
        let payload = SavePayload {
            state: serde_json::to_value(sample_doc()).expect("value"),
            rev: 2,
        };
        let env = save(&state, "r1", payload);
        assert!(env.ok, "{env:?}");
        let data = env.data.expect("data");
        assert_eq!(data["rev"], 2);
        assert!(data["bytes"].as_u64().unwrap_or(0) > 0);
    }

    #[test]
    fn save_rejects_a_structurally_invalid_document() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let payload = SavePayload {
            state: serde_json::json!({"nope": true}),
            rev: 1,
        };
        let env = save(&state, "r2", payload);
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_SCHEMA_INVALID"));
        assert!(!env.retryable, "retrying a bad document cannot help");
    }

    #[test]
    fn save_repairs_hostile_ids_before_writing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let mut doc = sample_doc();
        doc.tasks[0].id = r#"a" onclick="x"#.into();
        let payload = SavePayload {
            state: serde_json::to_value(doc).expect("value"),
            rev: 3,
        };
        let env = save(&state, "r3", payload);
        assert!(env.ok, "{env:?}");
        let raw = std::fs::read_to_string(dir.path().join("todos.json")).expect("read");
        assert!(
            !raw.contains("onclick"),
            "hostile id must be sanitised on write: {raw}"
        );
    }

    #[test]
    fn save_failure_keeps_the_dirty_flag_and_reports_a_retryable_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("data");
        let state = state_at(&root);
        // Replace `images/` with a *file* of the same name: the directory can no
        // longer be created, so the write path fails the way a locked or
        // read-only data directory would in production.
        std::fs::remove_dir_all(root.join("images")).expect("rm images");
        std::fs::write(root.join("images"), b"blocker").expect("block");
        let payload = SavePayload {
            state: serde_json::to_value(sample_doc()).expect("value"),
            rev: 1,
        };
        let env = save(&state, "r4", payload);
        assert!(!env.ok, "write into a blocked directory must fail: {env:?}");
        assert_eq!(env.code.as_deref(), Some("E_STORE_WRITE"));
        assert!(env.retryable);
        let status_env = status(&state, "r5");
        assert_eq!(status_env.data.expect("data")["dirty"], true);
    }

    #[test]
    fn tick_reports_archived_ids_so_the_ui_can_offer_undo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        bootstrap(&state, "", true, false);
        {
            let mut guard = state.lock().expect("lock");
            guard.doc.auto_archive.last_cycle = "2020-01".into();
            guard.doc.auto_archive.enabled = true;
            guard.doc.tasks = sample_doc().tasks;
            guard.doc.tasks[0].done = true;
            guard.doc.tasks[0].done_at = 10;
        }
        let env = tick(&state, "r6");
        assert!(env.ok, "{env:?}");
        let data = env.data.expect("data");
        assert_eq!(data["tasksArchived"], 1);
        assert_eq!(data["archivedIds"][0], "t1");
    }

    #[test]
    fn import_roundtrips_through_a_backup_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        bootstrap(&state, "", true, false);
        let backup = dir.path().join("backup.json");
        let mut doc = sample_doc();
        doc.lang = "en".into();
        std::fs::write(&backup, serde_json::to_string(&doc).expect("json")).expect("write");

        let env = import(&state, "r7", &backup.display().to_string());
        assert!(env.ok, "{env:?}");
        assert_eq!(env.data.expect("data")["state"]["lang"], "en");
    }

    #[test]
    fn import_of_a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let backup = dir.path().join("future.json");
        std::fs::write(&backup, r#"{"v":99,"tasks":[]}"#).expect("write");
        let env = import(&state, "r8", &backup.display().to_string());
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_SCHEMA_TOO_NEW"));
    }

    #[test]
    fn export_writes_the_exact_document() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        bootstrap(&state, "", true, false);
        let target = dir.path().join("out.json");
        let env = export(&state, "r9", &target.display().to_string());
        assert!(env.ok, "{env:?}");
        let text = std::fs::read_to_string(&target).expect("read");
        assert!(text.contains(&format!("\"v\":{SCHEMA_VERSION}")));
    }

    #[test]
    fn media_commands_enforce_the_name_whitelist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let env = delete_image(&state, "r10", "../../todos.json");
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_MEDIA_NAME"));
    }

    #[test]
    fn prune_uses_the_server_side_document_not_a_caller_list() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        bootstrap(&state, "", true, false);
        let images = dir.path().join("images");
        std::fs::write(images.join("keep.png"), b"x").expect("write");
        std::fs::write(images.join("orphan.png"), b"x").expect("write");
        {
            let mut guard = state.lock().expect("lock");
            guard.doc.tasks = vec![Task {
                id: "t1".into(),
                title: "a".into(),
                done: false,
                tags: vec![],
                subs: vec![],
                images: vec![bluetodo_core::model::ImageRef {
                    id: "i1".into(),
                    file: "keep.png".into(),
                    name: String::new(),
                    w: 0,
                    h: 0,
                }],
                due: String::new(),
                created_at: 1,
                done_at: 0,
                archived: false,
                archived_at: None,
            }];
        }
        let env = prune_images(&state, "r11");
        assert!(env.ok, "{env:?}");
        assert_eq!(env.data.expect("data")["removed"], 1);
        assert!(images.join("keep.png").exists());
        assert!(!images.join("orphan.png").exists());
    }

    #[test]
    fn resolve_image_refuses_traversal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let env = resolve_image(&state, "r12", "../todos.json");
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_MEDIA_NAME"));
    }

    #[test]
    fn request_ids_are_validated() {
        assert!(require_id("req-1").is_ok());
        assert!(require_id("a\"b").is_err());
    }

    #[test]
    fn geometry_rejects_nothing_but_clamps_the_size() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let payload = GeometryPayload {
            width: 9999,
            height: 1,
            x: None,
            y: None,
            topmost: None,
        };
        // No window handle in a unit test, so only the stored geometry changes.
        let env = set_geometry_no_window(&state, "r13", payload);
        assert!(env.ok, "{env:?}");
        assert_eq!(env.data.expect("data")["width"], 620);
        let guard = state.lock().expect("lock");
        assert_eq!(guard.window.height, 460);
    }

    /// Geometry path without an `AppHandle`, mirroring `set_geometry`'s
    /// persistence half so the clamping logic is covered head-lessly.
    #[cfg(test)]
    fn set_geometry_no_window(state: &SharedState, id: &str, payload: GeometryPayload) -> Envelope {
        set_geometry_selftest(state, id, payload)
    }

    #[test]
    fn compact_flag_roundtrips_through_the_geometry_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        {
            let mut guard = state.lock().expect("lock");
            guard.window.compact = true;
            guard.window.width = 420;
            guard.persist_window();
        }
        let text = std::fs::read_to_string(dir.path().join("window.ini")).expect("read");
        assert!(text.contains("compact=1"));
        let reloaded = WindowState::parse(&text);
        assert!(reloaded.compact);
        assert_eq!(reloaded.width, 420);
    }
}
