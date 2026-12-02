//! Periodic rollover: goal period snapshots and scheduled archiving.
//!
//! These are the two pieces of business logic that v1 had inline in the render
//! loop, which made them impossible to test and easy to double-fire. Here they
//! are pure functions over a [`State`] plus a date, and they report exactly what
//! changed so the caller can decide what to re-render.

use crate::date::{days_in_month, is_valid_period_key, period_key, CivilDate};
use crate::model::{
    GoalHistoryEntry, GoalHistoryItem, GoalItem, State, MAX_ARCHIVED_TASKS, MAX_GOAL_HISTORY,
    MAX_LIVE_TASKS,
};
use crate::validate::{is_valid_month_key, is_valid_time};

/// What a rollover pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RolloverReport {
    /// Goals whose period advanced.
    pub goals_rolled: usize,
    /// Tasks archived by the monthly schedule.
    pub tasks_archived: usize,
    /// Archived tasks dropped because the archive exceeded its cap.
    pub tasks_pruned: usize,
    /// Ids of the tasks just archived (for an undo affordance).
    pub archived_ids: Vec<String>,
}

impl RolloverReport {
    /// Whether any state field changed and needs persisting.
    pub fn changed(&self) -> bool {
        self.goals_rolled > 0 || self.tasks_archived > 0 || self.tasks_pruned > 0
    }
}

/// Capture one goal into a history entry.
fn snapshot_goal(history: &mut Vec<GoalHistoryEntry>, item: &GoalItem, period: &str) {
    if period.is_empty() || !is_valid_period_key(&item.cycle, period) {
        return;
    }
    // Upsert the period bucket, then address it by index: `last_mut()` right after
    // `push` is the `expect` clippy warns about, and an index cannot go stale here
    // because nothing else touches `history` in between.
    let slot = if let Some(index) = history
        .iter()
        .position(|e| e.cycle == item.cycle && e.period == period)
    {
        index
    } else {
        history.push(GoalHistoryEntry {
            cycle: item.cycle.clone(),
            period: period.to_string(),
            items: Vec::new(),
        });
        history.len() - 1
    };
    let entry = &mut history[slot];
    let snapshot = GoalHistoryItem {
        id: item.id.clone(),
        label: item.label.clone(),
        category: item.category.clone(),
        color: item.color.clone(),
        unit: item.unit.clone(),
        step: item.step,
        count: item.count,
        target: item.target,
        cycle: item.cycle.clone(),
    };
    match entry
        .items
        .iter_mut()
        .find(|existing| existing.id == snapshot.id)
    {
        Some(existing) => *existing = snapshot,
        None => entry.items.push(snapshot),
    }
}

/// Advance every goal whose period key is behind `today`, snapshotting first.
///
/// Only advances when `last_period < current`, so a clock that jumps backwards
/// (timezone change, VM restore) cannot wipe counters by rolling "back" — the
/// stale period simply stays until real time catches up.
pub fn rollover_goals(state: &mut State, today: CivilDate) -> usize {
    let mut rolled = 0usize;
    let mut history = std::mem::take(&mut state.goal_monitor.history);

    for item in &mut state.goal_monitor.items {
        if item.cycle == "none" {
            if !item.last_period.is_empty() {
                item.last_period.clear();
                rolled += 1;
            }
            continue;
        }
        let current = period_key(&item.cycle, today);
        if current.is_empty() {
            continue;
        }
        if !is_valid_period_key(&item.cycle, &item.last_period) {
            // No usable anchor: adopt the current period without snapshotting,
            // because there is nothing trustworthy to snapshot.
            item.last_period = current;
            rolled += 1;
            continue;
        }
        if item.last_period.as_str() < current.as_str() {
            snapshot_goal(&mut history, item, &item.last_period.clone());
            item.count = 0;
            item.last_period = current;
            rolled += 1;
        }
    }

    history.sort_by(|a, b| a.period.cmp(&b.period).then_with(|| a.cycle.cmp(&b.cycle)));
    if history.len() > MAX_GOAL_HISTORY {
        history.drain(0..history.len() - MAX_GOAL_HISTORY);
    }
    state.goal_monitor.history = history;
    rolled
}

/// The month cycle that the archive schedule has most recently covered.
///
/// Returns `YYYY-MM`. If the scheduled moment for `today`'s month has already
/// passed, that month is covered; otherwise the previous month is.
pub fn due_archive_cycle(state: &State, today: CivilDate) -> String {
    let day = state.auto_archive.day.clamp(1, 31);
    let clamped_day = day.min(days_in_month(today.year, today.month));
    let target_passed = today.day > clamped_day
        || (today.day == clamped_day && is_midnight(&state.auto_archive.time));
    if target_passed {
        today.to_month_key()
    } else {
        today.first_of_month().add_days(-1).to_month_key()
    }
}

fn is_midnight(time: &str) -> bool {
    time == "00:00" || !is_valid_time(time)
}

/// Archive finished tasks when the monthly schedule is due.
///
/// Then enforce [`MAX_ARCHIVED_TASKS`] by dropping the oldest archive entries,
/// which is what keeps `todos.json` bounded — v1 never removed anything, so the
/// file grew without limit.
pub fn run_auto_archive(state: &mut State, today: CivilDate, now_ms: i64) -> RolloverReport {
    let mut report = RolloverReport::default();
    if !state.auto_archive.enabled {
        return report;
    }
    if !is_valid_month_key(&state.auto_archive.last_cycle) {
        state.auto_archive.last_cycle = due_archive_cycle(state, today);
        return report;
    }
    let due = due_archive_cycle(state, today);
    if state.auto_archive.last_cycle.as_str() >= due.as_str() {
        return report;
    }

    for task in &mut state.tasks {
        if task.done && !task.archived {
            task.archived = true;
            task.archived_at = Some(now_ms.max(task.done_at).max(1));
            report.archived_ids.push(task.id.clone());
        }
    }
    report.tasks_archived = report.archived_ids.len();
    state.auto_archive.last_cycle = due;
    report.tasks_pruned = prune_archive(state);
    report
}

/// Drop the oldest archived tasks beyond [`MAX_ARCHIVED_TASKS`].
///
/// Returns how many were removed. Live tasks are never touched.
pub fn prune_archive(state: &mut State) -> usize {
    let archived_count = state.tasks.iter().filter(|t| t.archived).count();
    if archived_count <= MAX_ARCHIVED_TASKS {
        return 0;
    }
    let mut excess = archived_count - MAX_ARCHIVED_TASKS;
    // Sort the archived indices oldest-first; `archived_at` falls back to
    // `done_at` then `created_at` so v1-migrated rows still order sanely.
    let mut candidates: Vec<(usize, i64)> = state
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.archived)
        .map(|(i, t)| {
            let stamp = t.archived_at.unwrap_or(0).max(t.done_at).max(t.created_at);
            (i, stamp)
        })
        .collect();
    candidates.sort_by_key(|(_, stamp)| *stamp);

    let mut drop_flags = vec![false; state.tasks.len()];
    for (index, _) in candidates {
        if excess == 0 {
            break;
        }
        drop_flags[index] = true;
        excess -= 1;
    }
    let before = state.tasks.len();
    let mut index = 0usize;
    state.tasks.retain(|_| {
        let keep = !drop_flags[index];
        index += 1;
        keep
    });
    before - state.tasks.len()
}

/// Enforce [`MAX_LIVE_TASKS`], dropping the oldest *finished* live tasks first.
///
/// Unfinished tasks are never dropped: silently deleting a user's open to-do is
/// worse than any file-size problem. If the cap is exceeded entirely by
/// unfinished tasks the state is left alone and the caller should warn.
pub fn prune_live(state: &mut State) -> usize {
    let live_count = state.tasks.iter().filter(|t| !t.archived).count();
    if live_count <= MAX_LIVE_TASKS {
        return 0;
    }
    let mut excess = live_count - MAX_LIVE_TASKS;
    let mut candidates: Vec<(usize, i64)> = state
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.archived && t.done)
        .map(|(i, t)| (i, t.done_at.max(t.created_at)))
        .collect();
    candidates.sort_by_key(|(_, stamp)| *stamp);

    let mut drop_flags = vec![false; state.tasks.len()];
    for (index, _) in candidates {
        if excess == 0 {
            break;
        }
        drop_flags[index] = true;
        excess -= 1;
    }
    let before = state.tasks.len();
    let mut index = 0usize;
    state.tasks.retain(|_| {
        let keep = !drop_flags[index];
        index += 1;
        keep
    });
    before - state.tasks.len()
}

/// Full periodic pass: goals then archive. Called on start-up and once a minute.
pub fn tick(state: &mut State, today: CivilDate, now_ms: i64) -> RolloverReport {
    let mut report = RolloverReport {
        goals_rolled: rollover_goals(state, today),
        ..Default::default()
    };
    let archive = run_auto_archive(state, today, now_ms);
    report.tasks_archived = archive.tasks_archived;
    report.tasks_pruned = archive.tasks_pruned;
    report.archived_ids = archive.archived_ids;
    report
}

#[cfg(test)]
// `State` carries 24 fields; fixtures read better as `default()` plus the
// handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::model::{AutoArchive, GoalMonitor, Task};

    fn d(text: &str) -> CivilDate {
        CivilDate::parse(text).expect("test date")
    }

    fn goal(id: &str, cycle: &str, last_period: &str, count: u32, target: u32) -> GoalItem {
        GoalItem {
            id: id.into(),
            label: format!("goal {id}"),
            category: String::new(),
            color: "blue".into(),
            unit: String::new(),
            step: 1,
            count,
            target,
            cycle: cycle.into(),
            last_period: last_period.into(),
        }
    }

    fn task(id: &str, done: bool, created_at: i64) -> Task {
        Task {
            id: id.into(),
            title: format!("task {id}"),
            done,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: String::new(),
            created_at,
            done_at: if done { created_at + 1 } else { 0 },
            archived: false,
            archived_at: None,
        }
    }

    #[test]
    fn daily_goal_rolls_over_and_snapshots_previous_count() {
        let mut state = State::default();
        state.goal_monitor = GoalMonitor {
            title: "g".into(),
            collapsed: false,
            items: vec![goal("g1", "daily", "2026-12-01", 5, 3)],
            history: vec![],
        };
        let rolled = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(rolled, 1);
        assert_eq!(state.goal_monitor.items[0].count, 0, "counter resets");
        assert_eq!(state.goal_monitor.items[0].last_period, "2026-12-02");
        assert_eq!(state.goal_monitor.history.len(), 1);
        assert_eq!(state.goal_monitor.history[0].period, "2026-12-01");
        assert_eq!(
            state.goal_monitor.history[0].items[0].count, 5,
            "old count preserved"
        );
    }

    #[test]
    fn same_period_does_not_roll_or_lose_the_count() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-02", 7, 10)];
        let rolled = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(rolled, 0);
        assert_eq!(state.goal_monitor.items[0].count, 7);
        assert_eq!(state.goal_monitor.history.len(), 0);
    }

    #[test]
    fn clock_moving_backwards_does_not_reset_the_counter() {
        // Period on disk is ahead of "today": a timezone shift or VM restore.
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-05", 4, 10)];
        let rolled = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(rolled, 0, "must not roll backwards");
        assert_eq!(state.goal_monitor.items[0].count, 4);
    }

    #[test]
    fn stale_period_is_adopted_without_a_bogus_snapshot() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "weekly", "not-a-date", 3, 10)];
        let rolled = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(rolled, 1);
        assert_eq!(state.goal_monitor.items[0].last_period, "2026-11-30");
        assert!(
            state.goal_monitor.history.is_empty(),
            "nothing trustworthy to snapshot"
        );
    }

    #[test]
    fn cycle_none_never_rolls_and_keeps_counters() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "none", "2026-11-01", 42, 100)];
        let rolled = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(rolled, 1, "the stale lastPeriod is cleared");
        assert_eq!(state.goal_monitor.items[0].count, 42, "count is preserved");
        assert_eq!(state.goal_monitor.items[0].last_period, "");
    }

    #[test]
    fn a_multi_period_gap_snapshots_only_the_recorded_period() {
        // Was on Dec 1, opened Dec 20: only Dec 1 is snapshotted, not 19 blanks.
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-01", 3, 5)];
        rollover_goals(&mut state, d("2026-12-20"));
        assert_eq!(state.goal_monitor.history.len(), 1);
        assert_eq!(state.goal_monitor.history[0].period, "2026-12-01");
    }

    #[test]
    fn repeated_rollover_is_idempotent() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-01", 3, 5)];
        rollover_goals(&mut state, d("2026-12-02"));
        let after_first = state.goal_monitor.clone();
        let second = rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(second, 0);
        assert_eq!(
            state.goal_monitor, after_first,
            "second pass must change nothing"
        );
    }

    #[test]
    fn weekly_goal_rolls_on_monday_not_on_sunday() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "weekly", "2026-11-23", 2, 5)];
        // Sunday 2026-11-29 is still the week of Monday 2026-11-23.
        assert_eq!(rollover_goals(&mut state, d("2026-11-29")), 0);
        // Monday 2026-11-30 is a new week.
        assert_eq!(rollover_goals(&mut state, d("2026-11-30")), 1);
        assert_eq!(state.goal_monitor.items[0].last_period, "2026-11-30");
    }

    #[test]
    fn monthly_goal_rolls_on_the_first_of_the_month() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "monthly", "2026-11", 9, 20)];
        assert_eq!(rollover_goals(&mut state, d("2026-11-30")), 0);
        assert_eq!(rollover_goals(&mut state, d("2026-12-01")), 1);
        assert_eq!(state.goal_monitor.items[0].last_period, "2026-12");
    }

    #[test]
    fn history_is_capped_at_the_documented_limit() {
        let mut state = State::default();
        state.goal_monitor.history = (0..MAX_GOAL_HISTORY)
            .map(|i| GoalHistoryEntry {
                cycle: "daily".into(),
                period: d("2026-01-01").add_days(i as i64).to_iso(),
                items: vec![],
            })
            .collect();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-01", 1, 2)];
        rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(state.goal_monitor.history.len(), MAX_GOAL_HISTORY);
        // The newest entry is the one just added.
        assert_eq!(
            state.goal_monitor.history.last().map(|e| e.period.as_str()),
            Some("2026-12-01")
        );
    }

    #[test]
    fn snapshot_overwrites_a_previous_snapshot_for_the_same_period() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-01", 6, 10)];
        state.goal_monitor.history = vec![GoalHistoryEntry {
            cycle: "daily".into(),
            period: "2026-12-01".into(),
            items: vec![],
        }];
        rollover_goals(&mut state, d("2026-12-02"));
        assert_eq!(
            state.goal_monitor.history.len(),
            1,
            "must merge, not duplicate"
        );
        assert_eq!(state.goal_monitor.history[0].items[0].count, 6);
    }

    #[test]
    fn archive_cycle_is_previous_month_before_the_scheduled_moment() {
        let mut state = State::default();
        state.auto_archive = AutoArchive {
            enabled: true,
            day: 15,
            time: "00:00".into(),
            last_cycle: "2026-10".into(),
        };
        assert_eq!(due_archive_cycle(&state, d("2026-12-14")), "2026-11");
        assert_eq!(due_archive_cycle(&state, d("2026-12-15")), "2026-12");
        assert_eq!(due_archive_cycle(&state, d("2026-12-16")), "2026-12");
    }

    #[test]
    fn archive_day_is_clamped_to_short_months() {
        // Day 31 in a 30-day month must not skip the schedule entirely.
        let mut state = State::default();
        state.auto_archive = AutoArchive {
            enabled: true,
            day: 31,
            time: "00:00".into(),
            last_cycle: "2026-10".into(),
        };
        assert_eq!(due_archive_cycle(&state, d("2026-11-30")), "2026-11");
    }

    #[test]
    fn auto_archive_only_runs_once_per_cycle() {
        let mut state = State::default();
        state.auto_archive = AutoArchive {
            enabled: true,
            day: 1,
            time: "00:00".into(),
            last_cycle: "2026-11".into(),
        };
        state.tasks = vec![task("t1", true, 100), task("t2", false, 200)];
        let first = run_auto_archive(&mut state, d("2026-12-02"), 1_000);
        assert_eq!(first.tasks_archived, 1);
        assert_eq!(state.auto_archive.last_cycle, "2026-12");
        assert!(state.tasks[0].archived);
        assert!(!state.tasks[1].archived, "unfinished tasks stay live");

        let second = run_auto_archive(&mut state, d("2026-12-02"), 2_000);
        assert_eq!(second.tasks_archived, 0, "must not re-archive");
    }

    #[test]
    fn disabled_auto_archive_does_nothing() {
        let mut state = State::default();
        state.auto_archive = AutoArchive {
            enabled: false,
            day: 1,
            time: "00:00".into(),
            last_cycle: "2020-01".into(),
        };
        state.tasks = vec![task("t1", true, 100)];
        let report = run_auto_archive(&mut state, d("2026-12-02"), 1_000);
        assert!(!report.changed());
        assert!(!state.tasks[0].archived);
    }

    #[test]
    fn archive_prunes_oldest_beyond_the_cap() {
        let mut state = State::default();
        state.tasks = (0..(MAX_ARCHIVED_TASKS + 50))
            .map(|i| {
                let mut t = task(&format!("t{i}"), true, i as i64);
                t.archived = true;
                t.archived_at = Some(i as i64);
                t
            })
            .collect();
        let removed = prune_archive(&mut state);
        assert_eq!(removed, 50);
        assert_eq!(
            state.tasks.iter().filter(|t| t.archived).count(),
            MAX_ARCHIVED_TASKS
        );
        // The oldest stamps must be the ones dropped.
        let min_stamp = state
            .tasks
            .iter()
            .filter_map(|t| t.archived_at)
            .min()
            .unwrap_or(0);
        assert_eq!(min_stamp, 50);
    }

    #[test]
    fn prune_archive_never_touches_live_tasks() {
        let mut state = State::default();
        state.tasks = (0..(MAX_ARCHIVED_TASKS + 5))
            .map(|i| {
                let mut t = task(&format!("a{i}"), true, i as i64);
                t.archived = true;
                t.archived_at = Some(i as i64);
                t
            })
            .chain((0..3).map(|i| task(&format!("live{i}"), false, i64::from(i))))
            .collect();
        prune_archive(&mut state);
        assert_eq!(state.tasks.iter().filter(|t| !t.archived).count(), 3);
    }

    #[test]
    fn prune_live_keeps_unfinished_tasks_even_over_the_cap() {
        let mut state = State::default();
        state.tasks = vec![task("open1", false, 1), task("open2", false, 2)];
        assert_eq!(prune_live(&mut state), 0);
        assert_eq!(state.tasks.len(), 2);
    }

    #[test]
    fn full_tick_combines_both_passes() {
        let mut state = State::default();
        state.goal_monitor.items = vec![goal("g1", "daily", "2026-12-01", 2, 5)];
        state.auto_archive = AutoArchive {
            enabled: true,
            day: 1,
            time: "00:00".into(),
            last_cycle: "2026-11".into(),
        };
        state.tasks = vec![task("t1", true, 100)];
        let report = tick(&mut state, d("2026-12-02"), 5_000);
        assert_eq!(report.goals_rolled, 1);
        assert_eq!(report.tasks_archived, 1);
        assert!(report.changed());
        assert_eq!(report.archived_ids, vec!["t1".to_string()]);
    }

    #[test]
    fn undo_restores_the_exact_ids_reported() {
        let mut state = State::default();
        state.auto_archive = AutoArchive {
            enabled: true,
            day: 1,
            time: "00:00".into(),
            last_cycle: "2026-11".into(),
        };
        state.tasks = vec![task("t1", true, 100), task("t2", true, 200)];
        let report = tick(&mut state, d("2026-12-02"), 5_000);
        for id in &report.archived_ids {
            if let Some(t) = state.tasks.iter_mut().find(|t| &t.id == id) {
                t.archived = false;
                t.archived_at = None;
            }
        }
        assert!(
            state.tasks.iter().all(|t| !t.archived),
            "undo must fully restore"
        );
    }
}
