//! Headless self-test.
//!
//! `bluetodo.exe --selftest` runs the whole command surface against a temporary
//! data directory with no window, no webview and no display server, then exits
//! with a non-zero status on the first failure. CI uses this as the smoke test:
//! it proves the shipped binary actually loads, migrates, saves, verifies and
//! prunes, rather than only that it linked.

use std::path::Path;
use std::sync::Mutex;

use bluetodo_core::clock::{Clock, FixedClock};
use bluetodo_core::date::CivilDate;
use bluetodo_core::model::{GoalItem, ImageRef, State, Task};

use crate::protocol::Envelope;
use crate::state::{AppState, SharedState};

/// One check in the self-test run.
pub struct Check {
    /// Short stable name, printed in the report.
    pub name: &'static str,
    /// Whether it passed.
    pub passed: bool,
    /// Failure detail, empty when passed.
    pub detail: String,
}

impl Check {
    fn pass(name: &'static str) -> Self {
        Self {
            name,
            passed: true,
            detail: String::new(),
        }
    }
    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            passed: false,
            detail: detail.into(),
        }
    }
}

/// Summary of a self-test run.
pub struct Report {
    /// Individual checks in execution order.
    pub checks: Vec<Check>,
}

impl Report {
    /// Whether every check passed.
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }

    /// Render the report as plain text.
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        // Write into the buffer directly; `push_str(&format!(..))` allocates a
        // whole throw-away `String` per line.
        let _ = writeln!(out, "BlueTodo self-test (core {})", bluetodo_core::VERSION);
        out.push_str("----------------------------------------\n");
        for check in &self.checks {
            let mark = if check.passed { "PASS" } else { "FAIL" };
            let _ = writeln!(out, "[{mark}] {}", check.name);
            if !check.passed {
                let _ = writeln!(out, "       {}", check.detail);
            }
        }
        let passed = self.checks.iter().filter(|c| c.passed).count();
        out.push_str("----------------------------------------\n");
        let _ = writeln!(out, "{passed}/{} checks passed", self.checks.len());
        out
    }
}

fn today() -> CivilDate {
    CivilDate::parse("2026-12-02").expect("hard-coded test date")
}

fn fixed_clock() -> Box<dyn Clock> {
    Box::new(FixedClock::at(today()))
}

// `State` carries 24 fields; the fixture reads better as `default()` plus the
// few fields the checks actually exercise.
#[allow(clippy::field_reassign_with_default)]
fn sample_state() -> State {
    let mut state = State::default();
    state.tasks = vec![
        Task {
            id: "t1".into(),
            title: "自检测试任务".into(),
            done: false,
            tags: vec![],
            subs: vec![bluetodo_core::model::SubTask {
                id: "s1".into(),
                title: "子步骤".into(),
                done: false,
            }],
            images: vec![ImageRef {
                id: "i1".into(),
                file: "probe.png".into(),
                name: "probe.png".into(),
                w: 1,
                h: 1,
            }],
            due: "2026-12-05".into(),
            created_at: 1_000,
            done_at: 0,
            archived: false,
            archived_at: None,
        },
        Task {
            id: "t2".into(),
            title: "已完成".into(),
            done: true,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: String::new(),
            created_at: 2_000,
            done_at: 2_100,
            archived: false,
            archived_at: None,
        },
    ];
    state.goal_monitor.items = vec![GoalItem {
        id: "g1".into(),
        label: "每日阅读".into(),
        category: "学习".into(),
        color: "teal".into(),
        unit: "页".into(),
        step: 1,
        count: 4,
        target: 10,
        cycle: "daily".into(),
        last_period: "2026-12-02".into(),
    }];
    state.auto_archive.last_cycle = "2026-12".into();
    state
}

fn env_ok(name: &'static str, env: &Envelope) -> Check {
    if env.ok {
        Check::pass(name)
    } else {
        Check::fail(
            name,
            format!(
                "code={:?} message={:?}",
                env.code.as_deref().unwrap_or("-"),
                env.message.as_deref().unwrap_or("-")
            ),
        )
    }
}

/// Run every check against `root`.
///
/// `root` is created if missing and is expected to be a throw-away directory.
///
/// One linear function on purpose: this *is* the checklist, and a reader has to
/// be able to follow it top to bottom and match each block to a line of the CI
/// log. Splitting it into helper fns would scatter that mapping.
///
/// # Panics
///
/// Panics only if the built-in fixtures fail to build, which would mean the
/// crate itself is broken — never on ordinary filesystem errors, which are
/// recorded as failed checks instead.
#[allow(clippy::too_many_lines)]
pub fn run(root: &Path) -> Report {
    let mut checks = Vec::new();

    // 1. Layout
    match std::fs::create_dir_all(root) {
        Ok(()) => checks.push(Check::pass("create data directory")),
        Err(e) => {
            checks.push(Check::fail("create data directory", e.to_string()));
            return Report { checks };
        }
    }

    let shared: SharedState = match AppState::new(root, fixed_clock()) {
        Ok(state) => Mutex::new(state),
        Err(e) => {
            checks.push(Check::fail("open store", e.to_string()));
            return Report { checks };
        }
    };
    checks.push(Check::pass("open store"));

    if root.join("images").is_dir() {
        checks.push(Check::pass("images directory exists"));
    } else {
        checks.push(Check::fail(
            "images directory exists",
            "missing after Store::new",
        ));
    }

    // 2. Bootstrap on an empty directory
    let boot = crate::commands::bootstrap(&shared, "Ctrl+Alt+L", true, false);
    checks.push(env_ok("bootstrap on empty store", &boot));
    if let Some(data) = &boot.data {
        if data["caps"]["resize"] == true {
            checks.push(Check::pass("caps advertise resize"));
        } else {
            checks.push(Check::fail("caps advertise resize", "resize flag false"));
        }
        if data["state"]["locked"] == true {
            checks.push(Check::pass("fresh state starts locked"));
        } else {
            checks.push(Check::fail("fresh state starts locked", "locked is false"));
        }
    }

    // 3. Save a realistic document
    let doc = sample_state();
    let payload = crate::commands::SavePayload {
        state: serde_json::to_value(&doc).expect("serialise sample"),
        rev: 1,
    };
    let saved = crate::commands::save(&shared, "selftest-save", payload);
    checks.push(env_ok("store.save", &saved));
    if let Some(data) = &saved.data {
        let bytes = data["bytes"].as_u64().unwrap_or(0);
        if bytes > 0 {
            checks.push(Check::pass("save reports byte count"));
        } else {
            checks.push(Check::fail("save reports byte count", "bytes == 0"));
        }
    }

    // 4. The file on disk must be parseable and carry the sanitised shape
    let state_path = root.join(bluetodo_core::store::STATE_FILE);
    match std::fs::read_to_string(&state_path) {
        Ok(text) => {
            checks.push(Check::pass("state file exists"));
            if text.contains(&format!("\"v\":{}", bluetodo_core::model::SCHEMA_VERSION)) {
                checks.push(Check::pass("state file records schema version"));
            } else {
                checks.push(Check::fail(
                    "state file records schema version",
                    "missing v field",
                ));
            }
            match serde_json::from_str::<State>(&text) {
                Ok(parsed) => {
                    if parsed.tasks.len() == 2 {
                        checks.push(Check::pass("state file roundtrips tasks"));
                    } else {
                        checks.push(Check::fail(
                            "state file roundtrips tasks",
                            format!("expected 2 tasks, got {}", parsed.tasks.len()),
                        ));
                    }
                }
                Err(e) => checks.push(Check::fail("state file parses", e.to_string())),
            }
        }
        Err(e) => checks.push(Check::fail("state file exists", e.to_string())),
    }

    // 5. Reload must return the same document
    let reload = crate::commands::bootstrap(&shared, "Ctrl+Alt+L", true, false);
    checks.push(env_ok("bootstrap after save", &reload));
    if let Some(data) = &reload.data {
        let count = data["state"]["tasks"].as_array().map_or(0, Vec::len);
        if count == 2 {
            checks.push(Check::pass("reload restores tasks"));
        } else {
            checks.push(Check::fail(
                "reload restores tasks",
                format!("got {count} tasks"),
            ));
        }
    }

    // 6. Hostile id must be repaired, not persisted
    let mut hostile = sample_state();
    hostile.tasks[0].id = r#"x" data-act="delete"#.into();
    let payload = crate::commands::SavePayload {
        state: serde_json::to_value(&hostile).expect("serialise"),
        rev: 2,
    };
    let env = crate::commands::save(&shared, "selftest-hostile", payload);
    checks.push(env_ok("save accepts hostile payload", &env));
    match std::fs::read_to_string(&state_path) {
        Ok(text) if !text.contains("data-act") => {
            checks.push(Check::pass("hostile id is sanitised on disk"));
        }
        Ok(_) => checks.push(Check::fail(
            "hostile id is sanitised on disk",
            "injected attribute persisted",
        )),
        Err(e) => checks.push(Check::fail(
            "hostile id is sanitised on disk",
            e.to_string(),
        )),
    }

    // 7. Media import, resolve, prune
    let probe = root.join("probe-source.png");
    // 1x1 transparent PNG.
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    if std::fs::write(&probe, png).is_ok() {
        checks.push(Check::pass("write probe image"));
    } else {
        checks.push(Check::fail("write probe image", "cannot write"));
    }

    let imported = crate::commands::import_image(
        &shared,
        "selftest-import",
        crate::commands::ImportPayload {
            path: probe.display().to_string(),
            w: 1,
            h: 1,
        },
    );
    checks.push(env_ok("media.import", &imported));
    let imported_name = imported
        .data
        .as_ref()
        .and_then(|d| d["file"].as_str())
        .map(str::to_string);

    if let Some(name) = &imported_name {
        if root.join("images").join(name).is_file() {
            checks.push(Check::pass("imported image lands on disk"));
        } else {
            checks.push(Check::fail(
                "imported image lands on disk",
                format!("missing {name}"),
            ));
        }
        let resolved = crate::commands::resolve_image(&shared, "selftest-resolve", name);
        checks.push(env_ok("media.resolve", &resolved));
    }

    // A second orphan must be removed by prune while the referenced one stays.
    let orphan = root.join("images").join("orphan-selftest.png");
    let _ = std::fs::write(&orphan, png);
    {
        let mut guard = shared.lock().expect("lock");
        // Only the first task keeps an image; point it at the imported file so
        // it stays referenced.
        if let Some(name) = &imported_name {
            guard.doc.tasks[0].images = vec![ImageRef {
                id: "i1".into(),
                file: name.clone(),
                name: "probe.png".into(),
                w: 1,
                h: 1,
            }];
        }
    }
    let pruned = crate::commands::prune_images(&shared, "selftest-prune");
    checks.push(env_ok("media.prune", &pruned));
    if orphan.exists() {
        checks.push(Check::fail("prune removes orphan", "orphan still present"));
    } else {
        checks.push(Check::pass("prune removes orphan"));
    }
    if let Some(name) = &imported_name {
        if root.join("images").join(name).is_file() {
            checks.push(Check::pass("prune keeps referenced image"));
        } else {
            checks.push(Check::fail(
                "prune keeps referenced image",
                "referenced file deleted",
            ));
        }
    }

    // 8. Traversal must be refused
    let traversal =
        crate::commands::delete_image(&shared, "selftest-traversal", "../../todos.json");
    if !traversal.ok && traversal.code.as_deref() == Some("E_MEDIA_NAME") {
        checks.push(Check::pass("media name whitelist rejects traversal"));
    } else {
        checks.push(Check::fail(
            "media name whitelist rejects traversal",
            format!("code={:?}", traversal.code),
        ));
    }
    if state_path.is_file() {
        checks.push(Check::pass("state file survived traversal attempt"));
    } else {
        checks.push(Check::fail(
            "state file survived traversal attempt",
            "todos.json gone",
        ));
    }

    // 9. Tick archives finished tasks according to the schedule
    {
        let mut guard = shared.lock().expect("lock");
        guard.doc.auto_archive.last_cycle = "2020-01".into();
        guard.doc.auto_archive.enabled = true;
        guard.doc.tasks[1].done = true;
    }
    let ticked = crate::commands::tick(&shared, "selftest-tick");
    checks.push(env_ok("state.tick", &ticked));
    if let Some(data) = &ticked.data {
        if data["tasksArchived"].as_u64().unwrap_or(0) >= 1 {
            checks.push(Check::pass("tick archives finished tasks"));
        } else {
            checks.push(Check::fail(
                "tick archives finished tasks",
                "nothing archived",
            ));
        }
    }

    // 10. Export and import roundtrip
    let export_path = root.join("selftest-export.json");
    let exported = crate::commands::export(
        &shared,
        "selftest-export",
        &export_path.display().to_string(),
    );
    checks.push(env_ok("state.export", &exported));
    if export_path.is_file() {
        checks.push(Check::pass("export file written"));
        let imported = crate::commands::import(
            &shared,
            "selftest-import-backup",
            &export_path.display().to_string(),
        );
        checks.push(env_ok("state.import", &imported));
    } else {
        checks.push(Check::fail("export file written", "missing"));
    }

    // 11. A newer schema must be refused rather than mangled
    let future = root.join("selftest-future.json");
    let _ = std::fs::write(&future, r#"{"v":99,"tasks":[]}"#);
    let refused =
        crate::commands::import(&shared, "selftest-future", &future.display().to_string());
    if !refused.ok && refused.code.as_deref() == Some("E_SCHEMA_TOO_NEW") {
        checks.push(Check::pass("future schema refused"));
    } else {
        checks.push(Check::fail(
            "future schema refused",
            format!("code={:?}", refused.code),
        ));
    }

    // 12. Status must report a clean save state
    let status = crate::commands::status(&shared, "selftest-status");
    checks.push(env_ok("state.status", &status));
    if let Some(data) = &status.data {
        if data["dirty"] == false {
            checks.push(Check::pass("no dirty flag after successful saves"));
        } else {
            checks.push(Check::fail(
                "no dirty flag after successful saves",
                "dirty is true",
            ));
        }
    }

    // 13. Window geometry roundtrip through window.ini
    let geometry = crate::commands::GeometryPayload {
        width: 420,
        height: 700,
        x: Some(120),
        y: Some(48),
        topmost: Some(false),
    };
    let clamped = crate::commands::set_geometry_selftest(&shared, "selftest-geometry", geometry);
    checks.push(env_ok("window geometry stores", &clamped));
    let ini_path = root.join(bluetodo_core::store::WINDOW_FILE);
    match std::fs::read_to_string(&ini_path) {
        Ok(text) => {
            let parsed = bluetodo_core::wstate::WindowState::parse(&text);
            if parsed.width == 420 && parsed.height == 700 && !parsed.topmost {
                checks.push(Check::pass("window.ini roundtrips"));
            } else {
                checks.push(Check::fail(
                    "window.ini roundtrips",
                    format!(
                        "w={} h={} topmost={}",
                        parsed.width, parsed.height, parsed.topmost
                    ),
                ));
            }
        }
        Err(e) => checks.push(Check::fail("window.ini roundtrips", e.to_string())),
    }

    // 14. Corrupt primary must fall back to a backup
    let backup_path = root.join(bluetodo_core::store::BACKUP_FILE);
    if backup_path.is_file() {
        let _ = std::fs::write(&state_path, b"{ corrupted");
        let recovered = crate::commands::bootstrap(&shared, "", true, false);
        if recovered.ok {
            let source = recovered
                .data
                .as_ref()
                .and_then(|d| d["source"].as_str())
                .unwrap_or("-");
            if source == "backup" || source == "backup2" {
                checks.push(Check::pass("corrupt primary recovers from backup"));
            } else {
                checks.push(Check::fail(
                    "corrupt primary recovers from backup",
                    format!("source={source}"),
                ));
            }
        } else {
            checks.push(Check::fail(
                "corrupt primary recovers from backup",
                format!("code={:?}", recovered.code),
            ));
        }
    } else {
        checks.push(Check::fail(
            "corrupt primary recovers from backup",
            "no backup was rotated",
        ));
    }

    Report { checks }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_selftest_passes_on_a_clean_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = run(dir.path());
        let failed: Vec<String> = report
            .checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| format!("{}: {}", c.name, c.detail))
            .collect();
        assert!(
            report.ok(),
            "self-test failures: {failed:#?}\n{}",
            report.render()
        );
        assert!(
            report.checks.len() >= 25,
            "expected a meaningful number of checks"
        );
    }

    #[test]
    fn report_render_lists_every_check() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = run(dir.path());
        let text = report.render();
        assert!(text.contains("BlueTodo self-test"));
        for check in &report.checks {
            assert!(
                text.contains(check.name),
                "missing {} in report",
                check.name
            );
        }
    }

    #[test]
    fn selftest_is_repeatable_on_the_same_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(run(dir.path()).ok(), "first run");
        assert!(run(dir.path()).ok(), "second run must also pass");
    }
}
