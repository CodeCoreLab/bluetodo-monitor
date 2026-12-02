//! Validation and sanitisation of untrusted state.
//!
//! Everything crossing the IPC boundary is treated as hostile. The v1 build
//! only checked `typeof id === "string"` before interpolating ids into
//! `data-*` attributes, which let a crafted backup file forge DOM attributes.
//! Here ids are restricted to a strict `[A-Za-z0-9_-]` alphabet and re-generated
//! when they do not comply, so a sanitised state can never carry markup.

use crate::date::{is_valid_cycle, is_valid_period_key, period_key, CivilDate};
use crate::error::{Error, ErrorCode, Result};
use crate::model::{
    AutoArchive, GoalHistoryEntry, GoalHistoryItem, GoalItem, GoalMonitor, ImageRef, State,
    SubTask, TrackerItem, TrackerMonitor, COLORS, FONT_SIZES, MAX_GOAL_HISTORY, MAX_GOAL_ITEMS,
    MAX_IMAGES_PER_TASK, MAX_READABLE_VERSION, SCHEMA_VERSION, THEMES,
};

/// Maximum accepted length of a task title.
pub const MAX_TITLE_LEN: usize = 200;
/// Maximum accepted length of a tag name.
pub const MAX_TAG_NAME_LEN: usize = 20;
/// Maximum accepted length of a goal label.
pub const MAX_GOAL_LABEL_LEN: usize = 24;
/// Maximum accepted length of a tracker name.
pub const MAX_TRACKER_NAME_LEN: usize = 40;
/// Maximum accepted length of a category chip.
pub const MAX_CATEGORY_LEN: usize = 16;
/// Maximum accepted length of a unit suffix.
pub const MAX_UNIT_LEN: usize = 8;
/// Maximum accepted length of an identifier.
pub const MAX_ID_LEN: usize = 40;
/// Maximum accepted length of an image file name.
pub const MAX_IMAGE_NAME_LEN: usize = 120;

/// Alphabet permitted in an id. Deliberately excludes quotes, angle brackets,
/// whitespace and `|` so ids are safe in attributes *and* in the legacy
/// delimiter-joined IPC payloads.
fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Whether `id` is a well-formed identifier.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN && id.chars().all(is_id_char)
}

/// Keep `id` when it is well formed, otherwise mint a fresh one.
pub fn sanitize_id(id: &str) -> String {
    if is_valid_id(id) {
        id.to_string()
    } else {
        new_id()
    }
}

/// Mint a fresh identifier.
///
/// Not cryptographically random: ids only need to be unique within one user's
/// data file, and avoiding a `rand` dependency keeps the release binary small.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("t{:x}{:x}", nanos, seq & 0xffff)
}

/// Truncate to at most `max` **characters** (not bytes), then trim.
pub fn clip_chars(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    trimmed
        .chars()
        .take(max)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Coerce an arbitrary colour name onto the built-in palette.
pub fn sanitize_color(color: &str) -> String {
    if COLORS.contains(&color) {
        color.to_string()
    } else {
        "blue".to_string()
    }
}

/// Keep `value` when it is in `allowed`, else fall back to `fallback`.
fn one_of(value: &str, allowed: &[&str], fallback: &str) -> String {
    if allowed.contains(&value) {
        value.to_string()
    } else {
        fallback.to_string()
    }
}

/// Validate and clamp a whole document.
///
/// Never fails for repairable input: unknown tags are dropped, oversized fields
/// are truncated, impossible dates become empty, duplicate ids are re-minted.
/// Returns the sanitised state plus the number of repairs applied, which the
/// caller can surface as a "data was repaired" notice.
///
/// Deliberately one function: every step appends to the same `repairs` counter
/// and reads the id sets built by the steps before it. Splitting it would mean
/// threading a `&mut usize` and two `&[String]` through helpers, which is more
/// coupling than the line count is worth.
#[allow(clippy::too_many_lines)]
pub fn sanitize_state(input: State, today: CivilDate) -> (State, usize) {
    let mut repairs = 0usize;
    let mut out = State {
        v: SCHEMA_VERSION,
        ..State::default()
    };

    out.state_rev = input.state_rev;
    out.lang = one_of(&input.lang, &["zh", "en"], "zh");
    out.tasks.clear();
    out.tags.clear();

    // Tags first: tasks reference them by id, so the valid set must exist first.
    let mut seen_tag_ids: Vec<String> = Vec::new();
    for tag in input.tags {
        if tag.name.trim().is_empty() {
            repairs += 1;
            continue;
        }
        let mut tag = tag;
        tag.name = clip_chars(&tag.name, MAX_TAG_NAME_LEN);
        if tag.name.is_empty() {
            repairs += 1;
            continue;
        }
        tag.color = sanitize_color(&tag.color);
        let clean_id = sanitize_id(&tag.id);
        if clean_id != tag.id {
            repairs += 1;
        }
        tag.id = if seen_tag_ids.contains(&clean_id) {
            repairs += 1;
            new_id()
        } else {
            clean_id
        };
        seen_tag_ids.push(tag.id.clone());
        out.tags.push(tag);
    }

    let mut seen_task_ids: Vec<String> = Vec::new();
    for task in input.tasks {
        let title = clip_chars(&task.title, MAX_TITLE_LEN);
        if title.is_empty() && task.images.is_empty() {
            repairs += 1;
            continue;
        }
        let mut task = task;
        task.title = title;

        let clean_id = sanitize_id(&task.id);
        if clean_id != task.id {
            repairs += 1;
        }
        task.id = if seen_task_ids.contains(&clean_id) {
            repairs += 1;
            new_id()
        } else {
            clean_id
        };
        seen_task_ids.push(task.id.clone());

        // Drop references to tags that no longer exist; the UI would render a
        // phantom chip and filtering by it would match nothing.
        let before = task.tags.len();
        let mut kept_tags: Vec<String> = Vec::new();
        for tag_id in task.tags {
            if seen_tag_ids.contains(&tag_id) && !kept_tags.contains(&tag_id) {
                kept_tags.push(tag_id);
            }
        }
        repairs += before - kept_tags.len();
        task.tags = kept_tags;

        task.due = if CivilDate::parse(&task.due).is_some() {
            task.due
        } else {
            String::new()
        };

        let mut seen_sub_ids: Vec<String> = Vec::new();
        let mut subs = Vec::new();
        for sub in task.subs {
            let sub_title = clip_chars(&sub.title, MAX_TITLE_LEN);
            if sub_title.is_empty() {
                repairs += 1;
                continue;
            }
            let clean = sanitize_id(&sub.id);
            let id = if seen_sub_ids.contains(&clean) {
                repairs += 1;
                new_id()
            } else {
                if clean != sub.id {
                    repairs += 1;
                }
                clean
            };
            seen_sub_ids.push(id.clone());
            subs.push(SubTask {
                id,
                title: sub_title,
                done: sub.done,
            });
        }
        task.subs = subs;

        let mut images = Vec::new();
        for image in task.images {
            if images.len() >= MAX_IMAGES_PER_TASK {
                repairs += 1;
                break;
            }
            if !is_safe_image_name(&image.file) {
                repairs += 1;
                continue;
            }
            images.push(ImageRef {
                id: sanitize_id(&image.id),
                file: image.file,
                name: clip_chars(&image.name, MAX_IMAGE_NAME_LEN),
                w: image.w,
                h: image.h,
            });
        }
        task.images = images;

        // A done flag without a completion stamp breaks history grouping.
        if task.done && task.done_at <= 0 {
            task.done_at = task.created_at.max(1);
        }
        if !task.done && task.done_at != 0 {
            task.done_at = 0;
        }
        if task.archived && task.archived_at.is_none() {
            task.archived_at = Some(task.done_at.max(task.created_at));
        }
        if !task.archived && task.archived_at.is_some() {
            task.archived_at = None;
        }
        out.tasks.push(task);
    }

    out.filter = if input.filter == "all" || seen_tag_ids.contains(&input.filter) {
        input.filter
    } else {
        repairs += 1;
        "all".to_string()
    };
    out.locked = input.locked;
    out.show_done = input.show_done;
    out.add_tag = if seen_tag_ids.contains(&input.add_tag) {
        input.add_tag
    } else {
        out.tags.first().map(|t| t.id.clone()).unwrap_or_default()
    };
    out.font_size = one_of(&input.font_size, &FONT_SIZES, "normal");
    out.layout_mode = one_of(&input.layout_mode, &["split", "tabs"], "split");
    out.active_tab = one_of(&input.active_tab, &["todo", "monitor"], "todo");
    out.theme = one_of(&input.theme, &THEMES, "sky");
    // NaN must be rejected explicitly: `clamp` on NaN returns NaN, which would
    // propagate into a CSS percentage and blank the monitors pane.
    out.split_ratio = if input.split_ratio.is_finite() {
        input.split_ratio.clamp(0.25, 0.72)
    } else {
        repairs += 1;
        0.38
    };
    out.compact_pin = one_of(&input.compact_pin, &["", "todo", "goals", "trackers"], "");
    out.week_review = input.week_review;
    out.close_action = one_of(&input.close_action, &["tray", "exit"], "tray");
    out.monitors_collapsed = input.monitors_collapsed;
    out.onboarding_done = input.onboarding_done;
    out.auto_check_update = input.auto_check_update;

    let (goal_monitor, goal_repairs) = sanitize_goal_monitor(input.goal_monitor, today);
    out.goal_monitor = goal_monitor;
    repairs += goal_repairs;

    let (tracker_monitor, tracker_repairs) = sanitize_tracker_monitor(input.tracker_monitor, today);
    out.tracker_monitor = tracker_monitor;
    repairs += tracker_repairs;

    out.auto_archive = sanitize_auto_archive(input.auto_archive, today);

    (out, repairs)
}

fn sanitize_goal_monitor(input: GoalMonitor, today: CivilDate) -> (GoalMonitor, usize) {
    let mut repairs = 0usize;
    let mut out = GoalMonitor {
        title: if input.title.trim().is_empty() {
            "每日目标".to_string()
        } else {
            clip_chars(&input.title, MAX_TAG_NAME_LEN)
        },
        collapsed: input.collapsed,
        items: Vec::new(),
        history: Vec::new(),
    };

    let mut seen: Vec<String> = Vec::new();
    for item in input.items {
        if out.items.len() >= MAX_GOAL_ITEMS {
            repairs += 1;
            break;
        }
        let label = clip_chars(&item.label, MAX_GOAL_LABEL_LEN);
        if label.is_empty() {
            repairs += 1;
            continue;
        }
        let cycle = if is_valid_cycle(&item.cycle) {
            item.cycle.clone()
        } else {
            repairs += 1;
            "daily".to_string()
        };
        let clean_id = sanitize_id(&item.id);
        let id = if seen.contains(&clean_id) {
            repairs += 1;
            new_id()
        } else {
            if clean_id != item.id {
                repairs += 1;
            }
            clean_id
        };
        seen.push(id.clone());

        let last_period = if cycle == "none" {
            String::new()
        } else if is_valid_period_key(&cycle, &item.last_period) {
            item.last_period
        } else {
            repairs += 1;
            period_key(&cycle, today)
        };

        out.items.push(GoalItem {
            id,
            label,
            category: clip_chars(&item.category, MAX_CATEGORY_LEN),
            color: sanitize_color(&item.color),
            unit: clip_chars(&item.unit, MAX_UNIT_LEN),
            step: item.step.clamp(1, 9999),
            count: item.count.min(99_999),
            target: item.target.clamp(1, 99_999),
            cycle,
            last_period,
        });
    }

    out.history = sanitize_goal_history(input.history);
    (out, repairs)
}

fn sanitize_goal_history(input: Vec<GoalHistoryEntry>) -> Vec<GoalHistoryEntry> {
    let mut merged: Vec<GoalHistoryEntry> = Vec::new();
    for entry in input {
        if entry.cycle == "none" || !is_valid_cycle(&entry.cycle) {
            continue;
        }
        if !is_valid_period_key(&entry.cycle, &entry.period) {
            continue;
        }
        // Index-based upsert: `last_mut()` after `push` needs an `expect`, and a
        // second mutable borrow of `merged` here would not compile anyway.
        let slot = if let Some(index) = merged
            .iter()
            .position(|e| e.cycle == entry.cycle && e.period == entry.period)
        {
            index
        } else {
            merged.push(GoalHistoryEntry {
                cycle: entry.cycle.clone(),
                period: entry.period.clone(),
                items: Vec::new(),
            });
            merged.len() - 1
        };
        let slot = &mut merged[slot];
        for item in entry.items {
            if slot.items.len() >= MAX_GOAL_ITEMS {
                break;
            }
            let label = clip_chars(&item.label, MAX_GOAL_LABEL_LEN);
            if label.is_empty() {
                continue;
            }
            let id = sanitize_id(&item.id);
            let item = GoalHistoryItem {
                id,
                label,
                category: clip_chars(&item.category, MAX_CATEGORY_LEN),
                color: sanitize_color(&item.color),
                unit: clip_chars(&item.unit, MAX_UNIT_LEN),
                step: item.step.clamp(1, 9999),
                count: item.count.min(99_999),
                target: item.target.clamp(1, 99_999),
                cycle: slot.cycle.clone(),
            };
            match slot
                .items
                .iter_mut()
                .find(|existing| existing.id == item.id)
            {
                Some(existing) => *existing = item,
                None => slot.items.push(item),
            }
        }
    }

    merged.sort_by(|a, b| a.period.cmp(&b.period));
    if merged.len() > MAX_GOAL_HISTORY {
        merged.drain(0..merged.len() - MAX_GOAL_HISTORY);
    }
    merged
}

fn sanitize_tracker_monitor(input: TrackerMonitor, today: CivilDate) -> (TrackerMonitor, usize) {
    let mut repairs = 0usize;
    let mut out = TrackerMonitor {
        title: if input.title.trim().is_empty() {
            "天数追踪".to_string()
        } else {
            clip_chars(&input.title, MAX_TAG_NAME_LEN)
        },
        collapsed: input.collapsed,
        archived_collapsed: input.archived_collapsed,
        items: Vec::new(),
    };

    let mut seen: Vec<String> = Vec::new();
    for item in input.items {
        let name = clip_chars(&item.name, MAX_TRACKER_NAME_LEN);
        if name.is_empty() {
            repairs += 1;
            continue;
        }
        let clean_id = sanitize_id(&item.id);
        let id = if seen.contains(&clean_id) {
            repairs += 1;
            new_id()
        } else {
            if clean_id != item.id {
                repairs += 1;
            }
            clean_id
        };
        seen.push(id.clone());

        let mode = one_of(&item.mode, &["up", "down"], "up");
        let date = if CivilDate::parse(&item.date).is_some() {
            item.date
        } else {
            repairs += 1;
            today.to_iso()
        };
        // `paused` only means something for up-counters; a paused down-counter
        // would render a frozen "0 days left" forever.
        let status = if mode == "up" && item.status == "paused" {
            "paused"
        } else {
            "active"
        };

        out.items.push(TrackerItem {
            id,
            name,
            category: clip_chars(&item.category, MAX_CATEGORY_LEN),
            color: sanitize_color(&item.color),
            mode,
            date,
            status: status.to_string(),
            paused_days: if status == "paused" {
                item.paused_days
            } else {
                None
            },
            archived: item.archived,
            archived_days: if item.archived {
                item.archived_days
            } else {
                None
            },
        });
    }

    (out, repairs)
}

fn sanitize_auto_archive(input: AutoArchive, today: CivilDate) -> AutoArchive {
    let day = input.day.clamp(1, 31);
    let time = if is_valid_time(&input.time) {
        input.time
    } else {
        "00:00".to_string()
    };
    let last_cycle = if is_valid_month_key(&input.last_cycle) {
        input.last_cycle
    } else {
        baseline_last_cycle(day, &time, today)
    };
    AutoArchive {
        enabled: input.enabled,
        day,
        time,
        last_cycle,
    }
}

/// Whether `text` is a valid `HH:MM` wall-clock time.
pub fn is_valid_time(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return false;
    }
    let hh = text[0..2].parse::<u32>().ok();
    let mm = text[3..5].parse::<u32>().ok();
    matches!((hh, mm), (Some(h), Some(m)) if h < 24 && m < 60)
}

/// Whether `text` is a valid `YYYY-MM` month key.
pub fn is_valid_month_key(text: &str) -> bool {
    is_valid_period_key("monthly", text)
}

/// The last month cycle that the archive schedule has already covered.
///
/// If the configured moment for *this* month has passed, this month is already
/// covered; otherwise the previous month is the newest covered one.
pub fn baseline_last_cycle(day: u32, time: &str, today: CivilDate) -> String {
    let (hh, mm) = parse_hhmm(time);
    let target_day = day.min(crate::date::days_in_month(today.year, today.month));
    // The caller supplies a date only, so "has the scheduled moment passed?"
    // collapses to "is today at or past the target day". A 00:00 schedule counts
    // as reached on the target day itself; any later time needs that day over.
    let reached = today.day > target_day || (today.day == target_day && hh == 0 && mm == 0);
    if reached {
        today.to_month_key()
    } else {
        let first = today.first_of_month();
        first.add_days(-1).to_month_key()
    }
}

fn parse_hhmm(time: &str) -> (u32, u32) {
    if !is_valid_time(time) {
        return (0, 0);
    }
    (
        time[0..2].parse().unwrap_or(0),
        time[3..5].parse().unwrap_or(0),
    )
}

/// Whether `name` may be used as an image file name inside `<dataDir>/images/`.
///
/// Guards against path traversal and against names that would break the URL
/// used to serve the image to the webview.
pub fn is_safe_image_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_IMAGE_NAME_LEN {
        return false;
    }
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// Keys a document must share to be recognised as one.
///
/// `State` gives every field a `#[serde(default)]`, which is what makes v1
/// files and partial exports readable — but it also means *any* JSON object
/// deserialises successfully, so `{"nope":true}` would silently become an
/// empty document and overwrite the user's data. Requiring at least one known
/// key keeps the lenient default while closing that hole.
const DOCUMENT_KEYS: &[&str] = &[
    "v",
    "stateRev",
    "lang",
    "tags",
    "tasks",
    "filter",
    "locked",
    "showDone",
    "addTag",
    "fontSize",
    "layoutMode",
    "activeTab",
    "theme",
    "splitRatio",
    "compactPin",
    "weekReview",
    "closeAction",
    "monitorsCollapsed",
    "onboardingDone",
    "autoCheckUpdate",
    "goalMonitor",
    "trackerMonitor",
    "autoArchive",
];

/// Whether `value` is an object that shares at least one key with [`State`].
///
/// This is a *shape* check, not a schema check: the fields themselves are still
/// validated by [`sanitize_state`]. Its only job is to reject payloads that are
/// obviously not a document before they can overwrite one.
pub fn is_document_shaped(value: &serde_json::Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    DOCUMENT_KEYS.iter().any(|key| obj.contains_key(*key))
}

/// Parse untrusted JSON into a sanitised [`State`].
pub fn parse_state(json: &str, today: CivilDate) -> Result<(State, usize)> {
    let raw: State =
        serde_json::from_str(json).map_err(|e| Error::new(ErrorCode::JsonParse, e.to_string()))?;
    if raw.v > MAX_READABLE_VERSION {
        return Err(Error::new(
            ErrorCode::SchemaTooNew,
            format!(
                "state schema v{} is newer than supported v{}",
                raw.v, MAX_READABLE_VERSION
            ),
        ));
    }
    Ok(sanitize_state(raw, today))
}

#[cfg(test)]
// `State` carries 24 fields; fixtures read better as `default()` plus the
// handful of fields each test actually cares about.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::model::Task;

    fn today() -> CivilDate {
        CivilDate::parse("2026-12-02").expect("fixed test date")
    }

    fn task(id: &str, title: &str) -> Task {
        Task {
            id: id.into(),
            title: title.into(),
            done: false,
            tags: vec![],
            subs: vec![],
            images: vec![],
            due: String::new(),
            created_at: 1,
            done_at: 0,
            archived: false,
            archived_at: None,
        }
    }

    #[test]
    fn ids_reject_attribute_injection_payloads() {
        // The exact shape that broke v1: quoting out of a data-id attribute.
        let evil = r#"x" data-evil="1 autofocus onfocus="alert(1)"#;
        assert!(!is_valid_id(evil));
        let cleaned = sanitize_id(evil);
        assert!(is_valid_id(&cleaned), "{cleaned}");
        assert!(!cleaned.contains('"'));
        assert!(!cleaned.contains('<'));
        assert!(!cleaned.contains(' '));
        for payload in [
            "<img src=x onerror=alert(1)>",
            "a|b",
            "a/b",
            "id'; DROP TABLE",
            "  padded  ",
            "",
        ] {
            assert!(!is_valid_id(payload), "should reject {payload:?}");
            assert!(is_valid_id(&sanitize_id(payload)));
        }
    }

    #[test]
    fn valid_ids_survive_sanitisation_unchanged() {
        for good in ["t1", "abc-DEF_123", "x", "0"] {
            assert_eq!(sanitize_id(good), good);
        }
    }

    #[test]
    fn duplicate_ids_are_reminted_not_merged() {
        let mut state = State::default();
        state.tasks = vec![task("dup", "one"), task("dup", "two")];
        let (out, repairs) = sanitize_state(state, today());
        assert_eq!(out.tasks.len(), 2, "duplicates must not be dropped");
        assert_ne!(out.tasks[0].id, out.tasks[1].id);
        assert!(repairs >= 1);
    }

    #[test]
    fn unknown_tag_references_are_dropped() {
        let mut state = State::default();
        state.tags = vec![];
        let mut t = task("t1", "hello");
        t.tags = vec!["ghost".into()];
        state.tasks = vec![t];
        let (out, _) = sanitize_state(state, today());
        assert_eq!(out.tasks[0].tags.len(), 0);
    }

    #[test]
    fn filter_falls_back_to_all_when_tag_vanishes() {
        let mut state = State::default();
        state.filter = "ghost".into();
        let (out, _) = sanitize_state(state, today());
        assert_eq!(out.filter, "all");
    }

    #[test]
    fn nan_split_ratio_does_not_propagate() {
        let mut state = State::default();
        state.split_ratio = f64::NAN;
        let (out, repairs) = sanitize_state(state, today());
        assert!(out.split_ratio.is_finite());
        assert!((out.split_ratio - 0.38).abs() < 1e-9);
        assert!(repairs >= 1);
    }

    #[test]
    fn split_ratio_is_clamped_to_documented_range() {
        let mut state = State::default();
        state.split_ratio = 5.0;
        assert!((sanitize_state(state, today()).0.split_ratio - 0.72).abs() < 1e-9);
        let mut state = State::default();
        state.split_ratio = -1.0;
        assert!((sanitize_state(state, today()).0.split_ratio - 0.25).abs() < 1e-9);
    }

    #[test]
    fn impossible_dates_are_cleared() {
        let mut state = State::default();
        let mut t = task("t1", "x");
        t.due = "2026-02-30".into();
        state.tasks = vec![t];
        assert_eq!(sanitize_state(state, today()).0.tasks[0].due, "");
    }

    #[test]
    fn image_names_with_traversal_are_dropped() {
        let mut state = State::default();
        let mut t = task("t1", "x");
        t.images = vec![
            ImageRef {
                id: "i1".into(),
                file: "../../evil.png".into(),
                name: "e".into(),
                w: 0,
                h: 0,
            },
            ImageRef {
                id: "i2".into(),
                file: "ok_1.png".into(),
                name: "o".into(),
                w: 1,
                h: 1,
            },
        ];
        state.tasks = vec![t];
        let (out, _) = sanitize_state(state, today());
        assert_eq!(out.tasks[0].images.len(), 1);
        assert_eq!(out.tasks[0].images[0].file, "ok_1.png");
    }

    #[test]
    fn image_count_is_capped() {
        let mut state = State::default();
        let mut t = task("t1", "x");
        t.images = (0..40)
            .map(|i| ImageRef {
                id: format!("i{i}"),
                file: format!("f{i}.png"),
                name: String::new(),
                w: 0,
                h: 0,
            })
            .collect();
        state.tasks = vec![t];
        assert_eq!(
            sanitize_state(state, today()).0.tasks[0].images.len(),
            MAX_IMAGES_PER_TASK
        );
    }

    #[test]
    fn done_flag_and_timestamp_stay_consistent() {
        let mut state = State::default();
        let mut t = task("t1", "x");
        t.done = true;
        t.done_at = 0;
        state.tasks = vec![t];
        assert!(sanitize_state(state, today()).0.tasks[0].done_at > 0);

        let mut state = State::default();
        let mut t = task("t1", "x");
        t.done = false;
        t.done_at = 12345;
        state.tasks = vec![t];
        assert_eq!(sanitize_state(state, today()).0.tasks[0].done_at, 0);
    }

    #[test]
    fn goal_step_and_target_are_clamped_away_from_zero() {
        let mut state = State::default();
        state.goal_monitor.items = vec![GoalItem {
            id: "g1".into(),
            label: "read".into(),
            category: String::new(),
            color: "blue".into(),
            unit: String::new(),
            step: 0,
            count: 0,
            target: 0,
            cycle: "daily".into(),
            last_period: String::new(),
        }];
        let (out, _) = sanitize_state(state, today());
        assert_eq!(out.goal_monitor.items[0].step, 1);
        assert_eq!(out.goal_monitor.items[0].target, 1);
        // Empty lastPeriod must be filled so the first tick does not snapshot.
        assert_eq!(out.goal_monitor.items[0].last_period, "2026-12-02");
    }

    #[test]
    fn down_tracker_cannot_be_paused() {
        let mut state = State::default();
        state.tracker_monitor.items = vec![TrackerItem {
            id: "k1".into(),
            name: "race".into(),
            category: String::new(),
            color: "blue".into(),
            mode: "down".into(),
            date: "2026-12-31".into(),
            status: "paused".into(),
            paused_days: Some(9),
            archived: false,
            archived_days: None,
        }];
        let (out, _) = sanitize_state(state, today());
        assert_eq!(out.tracker_monitor.items[0].status, "active");
        assert!(out.tracker_monitor.items[0].paused_days.is_none());
    }

    #[test]
    fn goal_history_is_sorted_and_capped() {
        let mut state = State::default();
        state.goal_monitor.history = (0..120)
            .map(|i| GoalHistoryEntry {
                cycle: "monthly".into(),
                period: format!("20{:02}-01", (i % 100) as u32),
                items: vec![],
            })
            .collect();
        let (out, _) = sanitize_state(state, today());
        assert!(out.goal_monitor.history.len() <= MAX_GOAL_HISTORY);
        let mut sorted = out.goal_monitor.history.clone();
        sorted.sort_by(|a, b| a.period.cmp(&b.period));
        assert_eq!(out.goal_monitor.history, sorted);
    }

    #[test]
    fn time_and_month_key_validation() {
        assert!(is_valid_time("00:00"));
        assert!(is_valid_time("23:59"));
        assert!(!is_valid_time("24:00"));
        assert!(!is_valid_time("9:00"));
        assert!(!is_valid_time("00-00"));
        assert!(is_valid_month_key("2026-12"));
        assert!(!is_valid_month_key("2026-13"));
    }

    #[test]
    fn newer_schema_is_rejected_rather_than_mangled() {
        let json = r#"{"v":99,"tasks":[]}"#;
        let err = parse_state(json, today()).expect_err("must reject");
        assert_eq!(err.code, ErrorCode::SchemaTooNew);
    }

    #[test]
    fn malformed_json_maps_to_json_parse_code() {
        let err = parse_state("{not json", today()).expect_err("must reject");
        assert_eq!(err.code, ErrorCode::JsonParse);
    }

    #[test]
    fn clip_counts_characters_not_bytes() {
        // 4 CJK chars = 12 bytes; a byte-based clip would truncate mid-glyph.
        let text = "每日目标追踪";
        assert_eq!(clip_chars(text, 4), "每日目标");
        assert_eq!(clip_chars(text, 100), text);
    }
}
