//! Host-side application state shared by all IPC commands.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bluetodo_core::clock::Clock;
use bluetodo_core::store::Store;
use bluetodo_core::wstate::WindowState;
use bluetodo_core::State as DocState;

/// Everything the command handlers need, behind one mutex.
///
/// A single lock (rather than one per field) is deliberate: every command that
/// touches the document also needs the revision counter and the clock, so fine
/// grained locking would only add ordering hazards.
pub struct AppState {
    /// Document store rooted at the resolved data directory.
    pub store: Store,
    /// Current in-memory document, mirroring what was last written.
    pub doc: DocState,
    /// Revision of `doc`, incremented on each accepted save.
    pub rev: u64,
    /// Saved window geometry.
    pub window: WindowState,
    /// Whether a save is currently known to have failed.
    pub dirty: bool,
    /// Last error code from a failed save, for the status line.
    pub last_save_error: Option<String>,
    /// Label of the global hotkey that was actually bound, empty when the
    /// requested accelerator was unavailable.
    pub hotkey_label: String,
    /// Clock, injectable for the headless self-test.
    pub clock: Box<dyn Clock>,
}

impl AppState {
    /// Build from a resolved data directory.
    pub fn new(root: &Path, clock: Box<dyn Clock>) -> bluetodo_core::Result<Self> {
        let store = Store::new(root)?;
        let window = store
            .read_window()
            .map(|text| WindowState::parse(&text))
            .unwrap_or_default();
        Ok(Self {
            store,
            doc: DocState::default(),
            rev: 0,
            window,
            dirty: false,
            last_save_error: None,
            hotkey_label: String::new(),
            clock,
        })
    }

    /// The data directory in use.
    pub fn root(&self) -> &Path {
        self.store.root()
    }

    /// The images directory in use.
    pub fn images_dir(&self) -> PathBuf {
        self.store.images_dir()
    }

    /// Persist the window geometry.
    pub fn persist_window(&self) {
        let _ = self.store.write_window(&self.window.to_ini());
    }
}

/// Shared handle stored in Tauri's managed state.
pub type SharedState = Mutex<AppState>;

/// Resolve the data directory.
///
/// Order matches v1 so existing users keep their data: the `BLUETODO_DATA_DIR`
/// environment override, then a `data_dir.txt` pointer file, then
/// `%LOCALAPPDATA%\BlueTodo`.
pub fn resolve_data_dir(local_app_data: Option<&Path>) -> PathBuf {
    if let Ok(raw) = std::env::var("BLUETODO_DATA_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let base =
        local_app_data.map_or_else(|| std::env::temp_dir().join("BlueTodo"), Path::to_path_buf);

    let pointer = base.join("data_dir.txt");
    if let Ok(text) = std::fs::read_to_string(&pointer) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.exists() {
                return candidate;
            }
        }
    }

    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluetodo_core::clock::FixedClock;
    use bluetodo_core::date::CivilDate;

    fn fixed() -> Box<dyn Clock> {
        Box::new(FixedClock::at(
            CivilDate::parse("2026-12-02").expect("date"),
        ))
    }

    #[test]
    fn state_bootstraps_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(dir.path(), fixed()).expect("state");
        assert!(state.images_dir().is_dir());
        assert_eq!(state.rev, 0);
        assert!(!state.dirty);
    }

    #[test]
    fn window_geometry_is_read_at_startup() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("window.ini"), "w=420\nh=700\ntopmost=0\n").expect("seed");
        let state = AppState::new(dir.path(), fixed()).expect("state");
        assert_eq!(state.window.width, 420);
        assert_eq!(state.window.height, 700);
        assert!(!state.window.topmost);
    }

    #[test]
    fn env_override_wins_over_the_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let custom = dir.path().join("custom");
        std::env::set_var("BLUETODO_DATA_DIR", &custom);
        let resolved = resolve_data_dir(Some(dir.path()));
        std::env::remove_var("BLUETODO_DATA_DIR");
        assert_eq!(resolved, custom);
    }

    #[test]
    fn pointer_file_is_honoured_when_it_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("elsewhere");
        std::fs::create_dir_all(&target).expect("mkdir");
        std::fs::write(
            dir.path().join("data_dir.txt"),
            target.display().to_string(),
        )
        .expect("seed");
        std::env::remove_var("BLUETODO_DATA_DIR");
        assert_eq!(resolve_data_dir(Some(dir.path())), target);
    }

    #[test]
    fn stale_pointer_falls_back_to_the_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ghost = dir.path().join("ghost");
        std::fs::write(dir.path().join("data_dir.txt"), ghost.display().to_string()).expect("seed");
        std::env::remove_var("BLUETODO_DATA_DIR");
        assert_eq!(resolve_data_dir(Some(dir.path())), dir.path());
    }
}
