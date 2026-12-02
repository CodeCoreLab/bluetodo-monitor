//! Schema migration.
//!
//! v1 files carried `"v": 1` but no reader ever looked at it, so there was no
//! way to tell "old file, new meaning" from "corrupt file". Migration is now an
//! explicit chain keyed on `v`, and unknown future versions are rejected
//! instead of being silently coerced into the current shape.

use crate::date::{is_valid_period_key, period_key, CivilDate};
use crate::error::{Error, ErrorCode, Result};
use crate::model::{State, SCHEMA_VERSION};
use crate::validate::{sanitize_id, sanitize_state};

/// What the migrator did, so the caller can log it and surface a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationReport {
    /// Version found on disk before migration.
    pub from: u32,
    /// Version after migration.
    pub to: u32,
    /// How many field-level repairs sanitisation applied.
    pub repairs: usize,
}

impl MigrationReport {
    /// Whether anything at all changed.
    pub fn changed(&self) -> bool {
        self.from != self.to || self.repairs > 0
    }
}

/// Parse and migrate an on-disk document to [`SCHEMA_VERSION`].
///
/// Accepts any `v <= SCHEMA_VERSION`. A missing `v` is treated as v1, because
/// every real v1 file predates strict validation and some third-party exports
/// omitted the field.
pub fn migrate(json: &str, today: CivilDate) -> Result<(State, MigrationReport)> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| Error::new(ErrorCode::JsonParse, e.to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| Error::new(ErrorCode::SchemaInvalid, "root is not a JSON object"))?;

    let from = obj
        .get("v")
        .and_then(serde_json::Value::as_u64)
        .map_or(1, |v| v as u32);
    if from > SCHEMA_VERSION {
        return Err(Error::new(
            ErrorCode::SchemaTooNew,
            format!("file schema v{from} is newer than this build (v{SCHEMA_VERSION})"),
        ));
    }

    let mut state: State = serde_json::from_value(value)
        .map_err(|e| Error::new(ErrorCode::SchemaInvalid, e.to_string()))?;

    if from < 2 {
        upgrade_v1_to_v2(&mut state, today);
    }

    let (state, repairs) = sanitize_state(state, today);
    Ok((
        state,
        MigrationReport {
            from,
            to: SCHEMA_VERSION,
            repairs,
        },
    ))
}

/// v1 → v2 changes that need more than a default value.
///
/// * `stateRev` starts at 1 (v1 had none).
/// * Legacy goal monitors stored `twitterMonitor`/`projectMonitor`; by the time
///   serde sees them they are already flattened into `goalMonitor`/
///   `trackerMonitor` defaults, so only the period key needs repairing.
/// * Tasks gain `archivedAt`, derived from `doneAt` so pruning has an order.
fn upgrade_v1_to_v2(state: &mut State, today: CivilDate) {
    state.v = SCHEMA_VERSION;
    if state.state_rev == 0 {
        state.state_rev = 1;
    }

    for task in &mut state.tasks {
        task.id = sanitize_id(&task.id);
        if task.archived && task.archived_at.is_none() {
            let stamp = if task.done_at > 0 {
                task.done_at
            } else {
                task.created_at
            };
            if stamp > 0 {
                task.archived_at = Some(stamp);
            }
        }
        for sub in &mut task.subs {
            sub.id = sanitize_id(&sub.id);
        }
        for image in &mut task.images {
            image.id = sanitize_id(&image.id);
        }
    }

    for item in &mut state.goal_monitor.items {
        item.id = sanitize_id(&item.id);
        // A v1 item could hold a stale period key from a different cycle after
        // the user switched cycles; recomputing is the only safe repair.
        if item.cycle != "none" && !is_valid_period_key(&item.cycle, &item.last_period) {
            item.last_period = period_key(&item.cycle, today);
        }
    }
    for item in &mut state.tracker_monitor.items {
        item.id = sanitize_id(&item.id);
    }

    if state.auto_archive.last_cycle.is_empty() {
        let day = state.auto_archive.day;
        let time = state.auto_archive.time.clone();
        state.auto_archive.last_cycle = crate::validate::baseline_last_cycle(day, &time, today);
    }
}

#[cfg(test)]
// `State` carries 24 fields; fixtures read better as `default()` plus the
// handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::model::SCHEMA_VERSION;

    fn today() -> CivilDate {
        CivilDate::parse("2026-12-02").expect("fixed test date")
    }

    #[test]
    fn missing_version_is_treated_as_v1() {
        let json = r#"{"tasks":[{"id":"t1","title":"a","done":false}]}"#;
        let (state, report) = migrate(json, today()).expect("migrate");
        assert_eq!(report.from, 1);
        assert_eq!(report.to, SCHEMA_VERSION);
        assert_eq!(state.tasks.len(), 1);
        assert_eq!(state.state_rev, 1, "v2 must seed a revision");
    }

    #[test]
    fn already_current_file_is_not_rewritten_semantically() {
        let mut state = State::default();
        state.state_rev = 7;
        state.tasks = vec![crate::model::Task {
            id: "t1".into(),
            title: "keep".into(),
            done: false,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: String::new(),
            created_at: 100,
            done_at: 0,
            archived: false,
            archived_at: None,
        }];
        let json = serde_json::to_string(&state).expect("serialize");
        let (out, report) = migrate(&json, today()).expect("migrate");
        assert_eq!(report.from, SCHEMA_VERSION);
        assert_eq!(out.tasks[0].title, "keep");
        assert_eq!(out.state_rev, 7, "existing revision must be preserved");
    }

    #[test]
    fn future_schema_is_rejected_with_a_clear_code() {
        let json = r#"{"v":3,"tasks":[]}"#;
        let err = migrate(json, today()).expect_err("must reject");
        assert_eq!(err.code, ErrorCode::SchemaTooNew);
        assert!(err.message.contains("v3"));
    }

    #[test]
    fn non_object_root_is_a_schema_error() {
        let err = migrate("[1,2,3]", today()).expect_err("must reject");
        assert_eq!(err.code, ErrorCode::SchemaInvalid);
    }

    #[test]
    fn v1_archived_task_gains_an_archive_stamp() {
        let json = r#"{
            "v":1,
            "tasks":[{"id":"t1","title":"old","done":true,"doneAt":5000,"archived":true}]
        }"#;
        let (state, report) = migrate(json, today()).expect("migrate");
        assert_eq!(report.from, 1);
        assert_eq!(state.tasks[0].archived_at, Some(5000));
    }

    #[test]
    fn v1_stale_goal_period_is_recomputed() {
        let json = r#"{
            "v":1,
            "goalMonitor":{"items":[
                {"id":"g1","label":"run","cycle":"weekly","lastPeriod":"2026-12-02"}
            ]}
        }"#;
        // 2026-12-02 is a Wednesday, so it is not a valid weekly key.
        let (state, _) = migrate(json, today()).expect("migrate");
        assert_eq!(state.goal_monitor.items[0].last_period, "2026-11-30");
    }

    #[test]
    fn migration_is_idempotent() {
        let json = r#"{"v":1,"tasks":[{"id":"bad id\"","title":"x","done":false}]}"#;
        let (first, _) = migrate(json, today()).expect("first");
        let json2 = serde_json::to_string(&first).expect("serialize");
        let (second, report) = migrate(&json2, today()).expect("second");
        assert_eq!(first.tasks[0].id, second.tasks[0].id, "ids must be stable");
        assert_eq!(report.repairs, 0, "a migrated file needs no further repair");
    }
}
