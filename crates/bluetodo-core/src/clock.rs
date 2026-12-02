//! Deterministic clock abstraction.
//!
//! The core never reads the system clock directly. Tests inject a fixed
//! [`FixedClock`]; the host injects [`SystemClock`]. This is what makes the
//! "cross-midnight rollover" cases testable at all.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::date::CivilDate;

/// A source of "now".
pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> i64;

    /// Today's civil date in the user's local time zone.
    fn today(&self) -> CivilDate;
}

/// Wall-clock implementation.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }

    fn today(&self) -> CivilDate {
        self.today_from(0)
    }
}

impl SystemClock {
    /// Today's date shifted by `offset_days`, computed in UTC.
    ///
    /// The host converts local time to a UTC day number before calling this so
    /// that the arithmetic is time-zone independent; see
    /// [`local_offset_minutes`] for the conversion.
    pub fn today_from(&self, offset_days: i64) -> CivilDate {
        let now = self.now_ms();
        let offset_minutes = local_offset_minutes(now);
        let local_ms = now + i64::from(offset_minutes) * 60_000;
        let day = local_ms.div_euclid(86_400_000) + offset_days;
        CivilDate::from_day_number(day)
    }
}

/// Fixed clock for tests.
#[derive(Debug, Clone)]
pub struct FixedClock {
    /// Fake epoch milliseconds.
    pub now_ms: i64,
    /// Fake local date.
    pub today: CivilDate,
}

impl FixedClock {
    /// Build a fixed clock at local midnight of `today`.
    pub fn at(today: CivilDate) -> Self {
        Self {
            now_ms: today.to_day_number() * 86_400_000,
            today,
        }
    }
}

impl Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        self.now_ms
    }

    fn today(&self) -> CivilDate {
        self.today
    }
}

/// Local UTC offset in minutes for `epoch_ms`.
///
/// Windows does not expose the offset through `std`, and pulling in `chrono` for
/// one call is not worth it. Reading the `TZ_OFFSET_MINUTES` environment variable
/// keeps the logic testable; when it is absent the offset falls back to a
/// coarse approximation derived from `GetTimeZoneInformation` on Windows via the
/// `TZ`-less path — which is exactly zero, i.e. UTC.
///
/// The host is expected to set `TZ_OFFSET_MINUTES` from the OS during start-up;
/// see `src-tauri/src/main.rs`.
pub fn local_offset_minutes(_epoch_ms: i64) -> i32 {
    std::env::var("TZ_OFFSET_MINUTES")
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|v| (-720..=840).contains(v))
        .unwrap_or(0)
}

/// Today's date using the configured local offset.
pub fn today_local(now_ms: i64, offset_minutes: i32) -> CivilDate {
    let local_ms = now_ms + i64::from(offset_minutes) * 60_000;
    CivilDate::from_day_number(local_ms.div_euclid(86_400_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> CivilDate {
        CivilDate::parse(text).expect("test date")
    }

    #[test]
    fn fixed_clock_is_deterministic() {
        let clock = FixedClock::at(d("2026-12-02"));
        assert_eq!(clock.today(), d("2026-12-02"));
        assert_eq!(clock.now_ms(), d("2026-12-02").to_day_number() * 86_400_000);
    }

    #[test]
    fn offset_none_keeps_utc_day() {
        // 2026-12-02T00:00:00Z
        let now = d("2026-12-02").to_day_number() * 86_400_000;
        assert_eq!(today_local(now, 0), d("2026-12-02"));
    }

    #[test]
    fn positive_offset_can_advance_the_local_date() {
        // 23:30 UTC plus +8h lands on the next local day.
        let now = d("2026-12-02").to_day_number() * 86_400_000 + 23 * 3_600_000 + 30 * 60_000;
        assert_eq!(today_local(now, 0), d("2026-12-02"));
        assert_eq!(today_local(now, 480), d("2026-12-03"));
    }

    #[test]
    fn negative_offset_can_retreat_the_local_date() {
        // 02:00 UTC minus 5h lands on the previous local day.
        let now = d("2026-12-02").to_day_number() * 86_400_000 + 2 * 3_600_000;
        assert_eq!(today_local(now, -300), d("2026-12-01"));
    }

    #[test]
    fn day_number_conversion_handles_pre_epoch_times() {
        let before = d("1960-01-01").to_day_number() * 86_400_000;
        assert_eq!(today_local(before, 0), d("1960-01-01"));
    }
}
