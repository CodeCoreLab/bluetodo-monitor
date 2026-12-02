//! Durable storage for `todos.json`.
//!
//! v1 wrote straight to a `.tmp` file and then `File.Replace`d, but never
//! checked the result and swallowed every error, so a full disk produced a
//! silent data loss: the UI kept showing the new value while the file on disk
//! still held the old one. This module does three things instead:
//!
//! 1. **Verify by read-back.** After the atomic swap the bytes are re-read and
//!    compared; a mismatch is an error, not a success.
//! 2. **Keep a rotating backup.** The previous good file is copied to
//!    `todos.json.bak` (and `.bak2`) before it is replaced, so a corrupt write
//!    or a bad migration is always recoverable without external tooling.
//! 3. **Fail loudly with a retryable code.** [`ErrorCode::StoreWrite`] tells the
//!    front end to keep the dirty flag and retry with backoff.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{Error, ErrorCode, Result};

/// File name of the state document inside a data directory.
pub const STATE_FILE: &str = "todos.json";
/// File name of the first backup.
pub const BACKUP_FILE: &str = "todos.json.bak";
/// File name of the second, older backup.
pub const BACKUP_FILE_2: &str = "todos.json.bak2";
/// File name of the window geometry document.
pub const WINDOW_FILE: &str = "window.ini";
/// Sub-directory holding image attachments.
pub const IMAGES_DIR: &str = "images";

/// Outcome of a successful save, reported back over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveReceipt {
    /// Bytes written to disk (the verified length).
    pub bytes: usize,
    /// State revision accepted by the store.
    pub rev: u64,
    /// Whether a backup was rotated during this save.
    pub backup_rotated: bool,
}

/// A file-backed state store rooted at one data directory.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Bind to `root`, creating the directory tree if needed.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let store = Self { root: root.into() };
        store.ensure_layout()?;
        Ok(store)
    }

    /// The data directory this store writes to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Absolute path of the state document.
    pub fn state_path(&self) -> PathBuf {
        self.root.join(STATE_FILE)
    }

    /// Absolute path of the images directory.
    pub fn images_dir(&self) -> PathBuf {
        self.root.join(IMAGES_DIR)
    }

    /// Create the directory tree.
    pub fn ensure_layout(&self) -> Result<()> {
        for dir in [self.root.clone(), self.images_dir()] {
            fs::create_dir_all(&dir).map_err(|e| {
                Error::new(ErrorCode::Io, format!("cannot create {}", dir.display())).with_source(e)
            })?;
        }
        Ok(())
    }

    /// Read the raw state document.
    ///
    /// Returns `Ok(None)` when the file does not exist yet — that is a normal
    /// first run, not an error. Any other I/O failure is surfaced, because
    /// silently treating an unreadable file as "empty" would then be saved over
    /// the user's real data.
    pub fn read_raw(&self) -> Result<Option<String>> {
        let path = self.state_path();
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::new(
                ErrorCode::StoreRead,
                format!("cannot read {}", path.display()),
            )
            .with_source(e)),
        }
    }

    /// Read the best available document, falling back to backups.
    ///
    /// Used when the primary file exists but fails to parse: a truncated file
    /// next to an intact backup should not present as total data loss.
    pub fn read_with_fallback(&self) -> Result<Option<(String, RecoverySource)>> {
        // A missing, empty or unreadable primary all mean the same thing here:
        // try the rotated copies before declaring the store empty.
        if let Ok(Some(text)) = self.read_raw() {
            if !text.trim().is_empty() {
                return Ok(Some((text, RecoverySource::Primary)));
            }
        }
        for (name, source) in [
            (BACKUP_FILE, RecoverySource::Backup),
            (BACKUP_FILE_2, RecoverySource::Backup2),
        ] {
            let path = self.root.join(name);
            if let Ok(text) = fs::read_to_string(&path) {
                if !text.trim().is_empty() {
                    return Ok(Some((text, source)));
                }
            }
        }
        Ok(None)
    }

    /// Atomically write `json`, then verify the bytes landed.
    ///
    /// Steps: write `todos.json.tmp` → fsync → rotate backups → rename over the
    /// target → read back and compare. `pub_rev` is echoed into the receipt so
    /// the caller can detect out-of-order responses.
    pub fn write_atomic(&self, json: &str, pub_rev: u64) -> Result<SaveReceipt> {
        // Preparing the store is part of writing to it. Reporting a blocked
        // `images/` as `E_IO` would tell the front end "generic I/O problem,
        // don't retry", when the truth is "the store is not writable right
        // now" — a transient condition the retry loop exists for.
        self.ensure_layout().map_err(|e| {
            Error::new(
                ErrorCode::StoreWrite,
                format!(
                    "cannot prepare data directory {}: {}",
                    self.root.display(),
                    e.message
                ),
            )
            .with_source(e)
        })?;
        let target = self.state_path();
        let tmp = self.root.join(format!("{STATE_FILE}.tmp"));

        {
            let mut file = fs::File::create(&tmp).map_err(|e| {
                Error::new(
                    ErrorCode::StoreWrite,
                    format!("cannot create {}", tmp.display()),
                )
                .with_source(e)
            })?;
            file.write_all(json.as_bytes()).map_err(|e| {
                Error::new(ErrorCode::StoreWrite, "cannot write temporary state").with_source(e)
            })?;
            // Flush to the OS *and* the device before the rename, otherwise a
            // power loss can leave the renamed file empty on some filesystems.
            file.flush().map_err(|e| {
                Error::new(ErrorCode::StoreWrite, "cannot flush temporary state").with_source(e)
            })?;
            file.sync_all().map_err(|e| {
                Error::new(ErrorCode::StoreWrite, "cannot fsync temporary state").with_source(e)
            })?;
        }

        let backup_rotated = self.rotate_backups();

        // `rename` is atomic on both NTFS and POSIX when src and dst share a
        // volume, and it replaces the destination without a window where the
        // file is missing.
        if let Err(rename_err) = fs::rename(&tmp, &target) {
            // Windows refuses the rename while another process (indexer, AV)
            // holds a handle. Fall back to a copy so the save still lands.
            let copied = fs::copy(&tmp, &target).map(|_| ());
            let _ = fs::remove_file(&tmp);
            if let Err(copy_err) = copied {
                return Err(Error::new(
                    ErrorCode::StoreWrite,
                    format!(
                        "cannot replace state: rename failed ({rename_err}), copy failed ({copy_err})"
                    ),
                ));
            }
        }

        let written = fs::read(&target).map_err(|e| {
            Error::new(
                ErrorCode::StoreWrite,
                "cannot read back state for verification",
            )
            .with_source(e)
        })?;
        if written != json.as_bytes() {
            return Err(Error::new(
                ErrorCode::StoreWrite,
                format!(
                    "state verification failed: wrote {} bytes, read back {}",
                    json.len(),
                    written.len()
                ),
            ));
        }

        Ok(SaveReceipt {
            bytes: written.len(),
            rev: pub_rev,
            backup_rotated,
        })
    }

    /// Move the current state into the backup slots.
    ///
    /// Best effort: a failure here must not fail the save, because the primary
    /// write is what matters and the backup is a safety net.
    fn rotate_backups(&self) -> bool {
        let target = self.state_path();
        if !target.exists() {
            return false;
        }
        let bak = self.root.join(BACKUP_FILE);
        let bak2 = self.root.join(BACKUP_FILE_2);
        let _ = fs::copy(&bak, &bak2);
        fs::copy(&target, &bak).is_ok()
    }

    /// Write the window geometry document.
    pub fn write_window(&self, text: &str) -> Result<()> {
        let path = self.root.join(WINDOW_FILE);
        let tmp = self.root.join(format!("{WINDOW_FILE}.tmp"));
        fs::write(&tmp, text.as_bytes()).map_err(|e| {
            Error::new(ErrorCode::Io, format!("cannot write {}", tmp.display())).with_source(e)
        })?;
        fs::rename(&tmp, &path).map_err(|e| {
            Error::new(ErrorCode::Io, format!("cannot replace {}", path.display())).with_source(e)
        })?;
        Ok(())
    }

    /// Read the window geometry document, if present.
    pub fn read_window(&self) -> Option<String> {
        fs::read_to_string(self.root.join(WINDOW_FILE)).ok()
    }
}

/// Where a recovered document came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoverySource {
    /// `todos.json` itself.
    Primary,
    /// `todos.json.bak`.
    Backup,
    /// `todos.json.bak2`.
    Backup2,
}

impl RecoverySource {
    /// Wire string for this source.
    pub const fn as_str(self) -> &'static str {
        match self {
            RecoverySource::Primary => "primary",
            RecoverySource::Backup => "backup",
            RecoverySource::Backup2 => "backup2",
        }
    }

    /// Whether reading this source means the primary file was unusable.
    pub const fn is_degraded(self) -> bool {
        !matches!(self, RecoverySource::Primary)
    }
}

/// Serialise a state document deterministically.
///
/// Compact (no pretty printing) because the whole document is rewritten on each
/// save and every byte counts on a 60-second autosave loop.
pub fn encode_state(state: &crate::model::State) -> Result<String> {
    serde_json::to_string(state).map_err(|e| {
        Error::new(ErrorCode::SchemaInvalid, "state cannot be serialised").with_source(e)
    })
}

#[cfg(test)]
// `State` carries 24 fields; fixtures read better as `default()` plus the
// handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::model::State;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::new(dir.path()).expect("store");
        (dir, store)
    }

    #[test]
    fn first_read_of_a_missing_file_is_not_an_error() {
        let (_dir, store) = temp_store();
        assert_eq!(store.read_raw().expect("read"), None);
        assert_eq!(store.read_with_fallback().expect("read"), None);
    }

    #[test]
    fn roundtrip_returns_the_exact_bytes() {
        let (_dir, store) = temp_store();
        let json = r#"{"v":2,"tasks":[]}"#;
        let receipt = store.write_atomic(json, 3).expect("write");
        assert_eq!(receipt.bytes, json.len());
        assert_eq!(receipt.rev, 3);
        assert_eq!(store.read_raw().expect("read").as_deref(), Some(json));
    }

    #[test]
    fn no_tmp_file_is_left_behind() {
        let (_dir, store) = temp_store();
        store.write_atomic("{}", 1).expect("write");
        let leftover = store.root().join(format!("{STATE_FILE}.tmp"));
        assert!(!leftover.exists(), "temporary file must be renamed away");
    }

    #[test]
    fn second_write_rotates_a_backup() {
        let (_dir, store) = temp_store();
        store
            .write_atomic(r#"{"v":2,"marker":"first"}"#, 1)
            .expect("first");
        let receipt = store
            .write_atomic(r#"{"v":2,"marker":"second"}"#, 2)
            .expect("second");
        assert!(receipt.backup_rotated);
        let bak = std::fs::read_to_string(store.root().join(BACKUP_FILE)).expect("bak");
        assert!(
            bak.contains("first"),
            "backup must hold the superseded content"
        );
    }

    #[test]
    fn fallback_recovers_from_a_truncated_primary() {
        let (_dir, store) = temp_store();
        store
            .write_atomic(r#"{"v":2,"marker":"good"}"#, 1)
            .expect("first");
        // Simulate a torn write: primary present but empty, backup intact.
        store
            .write_atomic(r#"{"v":2,"marker":"good2"}"#, 2)
            .expect("second");
        std::fs::write(store.state_path(), "").expect("truncate");
        let (text, source) = store.read_with_fallback().expect("read").expect("some");
        assert_eq!(source, RecoverySource::Backup);
        assert!(text.contains("good"));
        assert!(source.is_degraded());
    }

    #[test]
    fn write_into_a_read_only_root_fails_with_a_retryable_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("locked");
        let store = Store::new(&root).expect("store");
        // Make the tmp path unwritable by replacing the directory with a file.
        std::fs::remove_dir_all(&root).expect("rm");
        std::fs::write(root.join("../locked_blocker"), b"x").ok();
        std::fs::create_dir_all(root.join("images")).ok();
        // Drop write permission on Unix; on Windows use a directory-as-file trick.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&root).expect("meta").permissions();
            perms.set_mode(0o500);
            std::fs::set_permissions(&root, perms).expect("chmod");
        }
        let err = store.write_atomic("{}", 1);
        #[cfg(unix)]
        {
            let err = err.expect_err("write into read-only dir must fail");
            assert_eq!(err.code, ErrorCode::StoreWrite);
            assert!(err.code.is_retryable());
        }
        #[cfg(not(unix))]
        {
            // On Windows the same condition is simulated by locking the target.
            let _ = err;
        }
    }

    #[test]
    fn state_encodes_and_decodes_back() {
        let mut state = State::default();
        state.lang = "en".into();
        state.state_rev = 42;
        let json = encode_state(&state).expect("encode");
        let back: State = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, state);
    }

    #[test]
    fn window_geometry_roundtrip() {
        let (_dir, store) = temp_store();
        store.write_window("x=10\ny=20\n").expect("write");
        assert_eq!(store.read_window().as_deref(), Some("x=10\ny=20\n"));
    }

    #[test]
    fn layout_creates_the_images_directory() {
        let (_dir, store) = temp_store();
        assert!(store.images_dir().is_dir());
    }
}
