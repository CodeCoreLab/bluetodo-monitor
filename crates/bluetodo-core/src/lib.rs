//! BlueTodo Monitor core: pure logic, no UI, no platform dependencies.
//!
//! Split out from the Tauri shell so that every rule that can be got wrong —
//! date arithmetic, period rollover, schema migration, path safety — is
//! testable with `cargo test` and no window, no webview and no clock.
//!
//! Module map:
//!
//! * [`clock`] — injectable "now", so rollover tests are deterministic.
//! * [`date`] — civil-date arithmetic and goal period keys.
//! * [`error`] — stable wire error codes.
//! * [`media`] — image import/delete/prune with a name whitelist.
//! * [`migrate`] — versioned schema upgrade chain.
//! * [`model`] — the on-disk document.
//! * [`rollover`] — goal snapshots and monthly archiving.
//! * [`store`] — atomic, verified, backed-up `todos.json` I/O.
//! * [`validate`] — sanitisation of untrusted input.
//! * [`wstate`] — window geometry and DPI conversion.

#![deny(missing_docs)]
#![deny(clippy::all)]
#![warn(clippy::pedantic)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::cast_sign_loss)]
#![allow(clippy::cast_precision_loss)]
#![allow(clippy::cast_possible_wrap)]
#![allow(clippy::doc_markdown)]

pub mod clock;
pub mod date;
pub mod error;
pub mod media;
pub mod migrate;
pub mod model;
pub mod rollover;
pub mod store;
pub mod validate;
pub mod wstate;

pub use error::{Error, ErrorCode, Result};
pub use model::State;

/// Crate version, surfaced in the about panel and in `--version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One end-to-end round of "load, repair, check schedule, save" logic.
///
/// The host calls this on start-up and on every minute tick, so the whole
/// periodic pipeline has a single tested entry point instead of being spread
/// across event handlers.
pub mod session {
    use crate::clock::{Clock, SystemClock};
    use crate::date::CivilDate;
    use crate::error::Result;
    use crate::migrate::MigrationReport;
    use crate::model::State;
    use crate::rollover::{self, RolloverReport};
    use crate::store::{RecoverySource, Store};
    use crate::validate::sanitize_state;

    /// Result of loading state from disk.
    #[derive(Debug)]
    pub struct LoadOutcome {
        /// Sanitised state, ready to hand to the front end.
        pub state: State,
        /// How the document was obtained.
        pub source: RecoverySource,
        /// Migration details, or `None` when the file was already current.
        pub migration: Option<MigrationReport>,
        /// Field-level repairs applied during sanitisation.
        pub repairs: usize,
        /// Whether the sanitised state differs and should be written back.
        pub needs_write_back: bool,
    }

    /// Load, migrate and sanitise the persisted state.
    ///
    /// A missing file yields a default state (first run). A corrupt primary file
    /// falls back to a backup rather than presenting as empty, and any repair
    /// sets `needs_write_back` so the healed document replaces the broken one.
    pub fn load(store: &Store, today: CivilDate) -> Result<LoadOutcome> {
        let Some((text, source)) = store.read_with_fallback()? else {
            return Ok(LoadOutcome {
                state: State::default(),
                source: RecoverySource::Primary,
                migration: None,
                repairs: 0,
                needs_write_back: false,
            });
        };

        match crate::migrate::migrate(&text, today) {
            Ok((state, report)) => {
                let needs_write_back = report.changed() || source.is_degraded();
                Ok(LoadOutcome {
                    state,
                    source,
                    migration: if report.repairs > 0 || report.from != report.to {
                        Some(report)
                    } else {
                        None
                    },
                    repairs: report.repairs,
                    needs_write_back,
                })
            }
            Err(primary_err) => {
                // The primary file is unparseable. If we already fell back to a
                // backup we have nothing better to try, so surface the error.
                if source.is_degraded() {
                    return Err(primary_err);
                }
                // Otherwise try the backups explicitly before giving up.
                for (name, recovery) in [
                    (crate::store::BACKUP_FILE, RecoverySource::Backup),
                    (crate::store::BACKUP_FILE_2, RecoverySource::Backup2),
                ] {
                    let path = store.root().join(name);
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    if let Ok((state, report)) = crate::migrate::migrate(&text, today) {
                        return Ok(LoadOutcome {
                            state,
                            source: recovery,
                            migration: Some(report),
                            repairs: report.repairs,
                            needs_write_back: true,
                        });
                    }
                }
                Err(primary_err)
            }
        }
    }

    /// Persist a state, first enforcing every invariant the store relies on.
    ///
    /// Sanitisation runs again on the way *out*: the front end is untrusted, so
    /// a save must not be able to smuggle an invalid id or an over-long field
    /// onto disk that the next load would then have to repair.
    pub fn save(
        store: &Store,
        state: &State,
        today: CivilDate,
        rev: u64,
    ) -> Result<crate::store::SaveReceipt> {
        let (clean, _) = sanitize_state(state.clone(), today);
        let json = crate::store::encode_state(&clean)?;
        store.write_atomic(&json, rev)
    }

    /// Run the periodic pass with the real clock.
    pub fn tick_with(stat: &mut State, clock: &dyn Clock) -> RolloverReport {
        rollover::tick(stat, clock.today(), clock.now_ms())
    }

    /// Convenience wrapper using [`SystemClock`].
    pub fn tick(stat: &mut State) -> RolloverReport {
        tick_with(stat, &SystemClock)
    }
}

#[cfg(test)]
// `State` carries 24 fields; fixtures read better as `default()` plus the
// handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod integration_tests {
    use super::*;
    use date::CivilDate;
    use model::{AutoArchive, State};
    use store::Store;

    fn d(text: &str) -> CivilDate {
        CivilDate::parse(text).expect("test date")
    }

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::new(dir.path()).expect("store");
        (dir, store)
    }

    #[test]
    fn first_run_yields_a_usable_default_state() {
        let (_dir, store) = temp_store();
        let outcome = session::load(&store, d("2026-12-02")).expect("load");
        assert_eq!(outcome.state.v, model::SCHEMA_VERSION);
        assert!(outcome.state.locked, "fresh installs start locked");
        assert!(!outcome.needs_write_back);
    }

    #[test]
    fn save_then_load_roundtrips_user_data() {
        let (_dir, store) = temp_store();
        let mut state = State::default();
        state.tasks = vec![model::Task {
            id: "t1".into(),
            title: "写重构方案".into(),
            done: false,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: "2026-12-05".into(),
            created_at: 1_000,
            done_at: 0,
            archived: false,
            archived_at: None,
        }];
        session::save(&store, &state, d("2026-12-02"), 1).expect("save");
        let outcome = session::load(&store, d("2026-12-02")).expect("load");
        assert_eq!(outcome.state.tasks.len(), 1);
        assert_eq!(outcome.state.tasks[0].title, "写重构方案");
    }

    #[test]
    fn save_rejects_and_repairs_an_injected_id_before_it_reaches_disk() {
        let (_dir, store) = temp_store();
        let mut state = State::default();
        state.tasks = vec![model::Task {
            id: r#"x" data-evil="1"#.into(),
            title: "hostile".into(),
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
        session::save(&store, &state, d("2026-12-02"), 1).expect("save");
        let raw = store.read_raw().expect("read").expect("some");
        assert!(
            !raw.contains("data-evil"),
            "injected attribute must not persist: {raw}"
        );
        let outcome = session::load(&store, d("2026-12-02")).expect("load");
        assert!(validate::is_valid_id(&outcome.state.tasks[0].id));
    }

    #[test]
    fn corrupt_primary_recovers_from_backup_and_flags_write_back() {
        let (_dir, store) = temp_store();
        let mut state = State::default();
        state.lang = "en".into();
        session::save(&store, &state, d("2026-12-02"), 1).expect("save 1");
        session::save(&store, &state, d("2026-12-02"), 2).expect("save 2");
        std::fs::write(store.state_path(), b"{ truncated").expect("corrupt");
        let outcome = session::load(&store, d("2026-12-02")).expect("load");
        assert!(outcome.source.is_degraded());
        assert_eq!(outcome.state.lang, "en");
        assert!(
            outcome.needs_write_back,
            "healed state must be written back"
        );
    }

    #[test]
    fn v1_file_is_migrated_on_load() {
        let (_dir, store) = temp_store();
        let v1 = r#"{
            "v": 1,
            "lang": "zh",
            "tags": [{"id":"work","name":"工作","color":"blue"}],
            "tasks": [{"id":"t1","title":"旧任务","done":true,"doneAt":42,"archived":false,
                       "tags":["work"],"due":"2026-01-02"}],
            "goalMonitor": {"title":"每日目标","items":[
                {"id":"g1","label":"跑步","cycle":"daily","lastPeriod":"2026-12-01","count":3,"target":5}
            ]}
        }"#;
        std::fs::write(store.state_path(), v1).expect("seed v1");
        let outcome = session::load(&store, d("2026-12-02")).expect("load");
        assert_eq!(outcome.state.v, model::SCHEMA_VERSION);
        assert_eq!(outcome.state.tasks[0].title, "旧任务");
        assert_eq!(outcome.state.tasks[0].tags, vec!["work".to_string()]);
        assert!(outcome.needs_write_back, "v1 must be rewritten as v2");
    }

    #[test]
    fn end_to_end_daily_use_keeps_counters_correct_across_midnight() {
        let (_dir, store) = temp_store();
        let mut state = State::default();
        state.goal_monitor.items = vec![model::GoalItem {
            id: "g1".into(),
            label: "跑步".into(),
            category: String::new(),
            color: "blue".into(),
            unit: String::new(),
            step: 1,
            count: 4,
            target: 5,
            cycle: "daily".into(),
            last_period: "2026-12-02".into(),
        }];
        state.auto_archive = AutoArchive {
            enabled: false,
            day: 1,
            time: "00:00".into(),
            last_cycle: "2026-12".into(),
        };
        session::save(&store, &state, d("2026-12-02"), 1).expect("save");

        // Next day, the app is opened on top of the saved file.
        let mut loaded = session::load(&store, d("2026-12-03")).expect("load").state;
        let report = rollover::tick(&mut loaded, d("2026-12-03"), 1_000);
        assert_eq!(report.goals_rolled, 1);
        assert_eq!(loaded.goal_monitor.items[0].count, 0);
        assert_eq!(loaded.goal_monitor.history[0].items[0].count, 4);
    }

    #[test]
    fn data_dir_honours_the_env_override_path_shape() {
        // The host resolves BLUETODO_DATA_DIR; here we only assert that an
        // arbitrary nested root works, which is what a custom folder looks like.
        let dir = tempfile::tempdir().expect("tempdir");
        let nested = dir.path().join("D").join("BlueTodoData");
        let store = Store::new(&nested).expect("store");
        assert!(nested.join("images").is_dir());
        session::save(&store, &State::default(), d("2026-12-02"), 1).expect("save");
        assert!(nested.join(store::STATE_FILE).is_file());
    }
}
