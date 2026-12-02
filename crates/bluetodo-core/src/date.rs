//! Calendar arithmetic and goal-period keys.
//!
//! All functions here are pure: the caller supplies "today" instead of reading
//! the clock, which makes every rollover edge case testable without mocking
//! time. Dates are proleptic-Gregorian civil dates represented as
//! `YYYY-MM-DD`; day arithmetic goes through a day-number conversion so it is
//! immune to DST and leap-second noise.

use crate::model::GOAL_CYCLES;

/// A civil date, with no time zone or time-of-day component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    /// Full Gregorian year.
    pub year: i32,
    /// Month, 1..=12.
    pub month: u32,
    /// Day of month, 1..=31.
    pub day: u32,
}

impl CivilDate {
    /// Construct without validation. Only for internal use after a check.
    const fn new(year: i32, month: u32, day: u32) -> Self {
        Self { year, month, day }
    }

    /// Parse `YYYY-MM-DD`, rejecting impossible dates such as `2026-02-30`.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        let year = parse_digits(&bytes[0..4])? as i32;
        let month = parse_digits(&bytes[5..7])?;
        let day = parse_digits(&bytes[8..10])?;
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Self::new(year, month, day))
    }

    /// Render as `YYYY-MM-DD`.
    pub fn to_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Render as `YYYY-MM`, the monthly period key.
    pub fn to_month_key(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    /// Days since 1970-01-01, negative before it.
    pub fn to_day_number(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// Inverse of [`Self::to_day_number`].
    pub fn from_day_number(days: i64) -> Self {
        let (year, month, day) = civil_from_days(days);
        Self::new(year, month, day)
    }

    /// Offset by a whole number of days.
    #[must_use]
    pub fn add_days(self, delta: i64) -> Self {
        Self::from_day_number(self.to_day_number() + delta)
    }

    /// ISO weekday, Monday = 1 .. Sunday = 7.
    pub fn iso_weekday(self) -> u32 {
        // 1970-01-01 was a Thursday (ISO 4).
        let shifted = self.to_day_number() + 3;
        (shifted.rem_euclid(7) + 1) as u32
    }

    /// Monday of the week containing this date.
    #[must_use]
    pub fn monday_of_week(self) -> Self {
        self.add_days(-(i64::from(self.iso_weekday()) - 1))
    }

    /// First day of the month.
    #[must_use]
    pub fn first_of_month(self) -> Self {
        Self::new(self.year, self.month, 1)
    }

    /// Whole days from `self` to `other`; positive when `other` is later.
    pub fn days_until(self, other: Self) -> i64 {
        other.to_day_number() - self.to_day_number()
    }

    /// Whether this date is a real calendar date in `year`/`month`.
    pub fn is_valid_ymd(year: i32, month: u32, day: u32) -> bool {
        (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
    }
}

fn parse_digits(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(b - b'0');
    }
    Some(value)
}

/// Number of days in the given month, honouring Gregorian leap rules.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Gregorian leap-year test.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(if month <= 2 { year - 1 } else { year });
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's `civil_from_days`: inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y } as i32, m, d)
}

/// Whether `cycle` is one of the four supported values.
pub fn is_valid_cycle(cycle: &str) -> bool {
    GOAL_CYCLES.contains(&cycle)
}

/// Period key for `cycle` covering `date`.
///
/// * `daily`   → `YYYY-MM-DD`
/// * `weekly`  → `YYYY-MM-DD` of that week's **Monday**
/// * `monthly` → `YYYY-MM`
/// * `none`    → empty string (the goal never rolls over)
pub fn period_key(cycle: &str, date: CivilDate) -> String {
    match cycle {
        "daily" => date.to_iso(),
        "weekly" => date.monday_of_week().to_iso(),
        "monthly" => date.to_month_key(),
        _ => String::new(),
    }
}

/// Whether `key` is syntactically valid for `cycle`.
pub fn is_valid_period_key(cycle: &str, key: &str) -> bool {
    match cycle {
        "daily" => CivilDate::parse(key).is_some(),
        "weekly" => CivilDate::parse(key).is_some_and(|d| d.iso_weekday() == 1),
        "monthly" => {
            let b = key.as_bytes();
            b.len() == 7
                && b[4] == b'-'
                && parse_digits(&b[0..4]).is_some()
                && parse_digits(&b[5..7]).is_some_and(|m| (1..=12).contains(&m))
        }
        _ => false,
    }
}

/// Up-counting tracker: days elapsed including the anchor day itself.
///
/// `start` in the future yields 0 rather than a negative "days elapsed".
pub fn tracker_up_days(start: CivilDate, today: CivilDate) -> u32 {
    let delta = start.days_until(today);
    if delta < 0 {
        0
    } else {
        u32::try_from(delta + 1).unwrap_or(u32::MAX)
    }
}

/// Down-counting tracker: days remaining until `deadline`, 0 once passed.
pub fn tracker_down_days(deadline: CivilDate, today: CivilDate) -> u32 {
    let delta = today.days_until(deadline);
    if delta <= 0 {
        0
    } else {
        u32::try_from(delta).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> CivilDate {
        CivilDate::parse(text).unwrap_or_else(|| panic!("bad test date {text}"))
    }

    #[test]
    fn parses_and_rejects_impossible_dates() {
        assert_eq!(d("2026-12-02"), CivilDate::new(2026, 12, 2));
        assert!(CivilDate::parse("2026-02-30").is_none());
        assert!(CivilDate::parse("2026-13-01").is_none());
        assert!(CivilDate::parse("2026-00-10").is_none());
        assert!(CivilDate::parse("2026-1-10").is_none());
        assert!(CivilDate::parse("").is_none());
        assert!(CivilDate::parse("2026/12/02").is_none());
        // 2024 is a leap year, 2026 is not.
        assert!(CivilDate::parse("2024-02-29").is_some());
        assert!(CivilDate::parse("2026-02-29").is_none());
        // Century rule: 1900 not leap, 2000 leap.
        assert!(CivilDate::parse("1900-02-29").is_none());
        assert!(CivilDate::parse("2000-02-29").is_some());
    }

    #[test]
    fn epoch_and_roundtrip() {
        assert_eq!(d("1970-01-01").to_day_number(), 0);
        assert_eq!(CivilDate::from_day_number(0), d("1970-01-01"));
        for iso in [
            "1969-12-31",
            "2000-02-29",
            "2026-12-02",
            "2100-03-01",
            "1899-07-04",
        ] {
            let date = d(iso);
            assert_eq!(
                CivilDate::from_day_number(date.to_day_number()),
                date,
                "{iso}"
            );
        }
    }

    #[test]
    fn iso_weekday_matches_known_anchors() {
        // 2026-12-02 is a Wednesday.
        assert_eq!(d("2026-12-02").iso_weekday(), 3);
        assert_eq!(d("1970-01-01").iso_weekday(), 4);
        assert_eq!(d("2026-11-30").iso_weekday(), 1);
        assert_eq!(d("2026-11-29").iso_weekday(), 7);
    }

    #[test]
    fn weekly_key_is_monday_of_the_week() {
        // Wednesday 2026-12-02 belongs to the week starting Monday 2026-11-30.
        assert_eq!(period_key("weekly", d("2026-12-02")), "2026-11-30");
        // Sunday 2026-11-29 must map to the *previous* Monday.
        assert_eq!(period_key("weekly", d("2026-11-29")), "2026-11-23");
        // A Monday maps to itself.
        assert_eq!(period_key("weekly", d("2026-11-30")), "2026-11-30");
    }

    #[test]
    fn period_keys_per_cycle() {
        let date = d("2026-12-02");
        assert_eq!(period_key("daily", date), "2026-12-02");
        assert_eq!(period_key("monthly", date), "2026-12");
        assert_eq!(period_key("none", date), "");
        assert_eq!(period_key("bogus", date), "");
    }

    #[test]
    fn period_key_validation_is_strict() {
        assert!(is_valid_period_key("daily", "2026-12-02"));
        assert!(!is_valid_period_key("daily", "2026-02-30"));
        assert!(is_valid_period_key("monthly", "2026-12"));
        assert!(!is_valid_period_key("monthly", "2026-13"));
        assert!(!is_valid_period_key("monthly", "2026-12-02"));
        // Weekly keys must land on a Monday, otherwise rollover math double-fires.
        assert!(is_valid_period_key("weekly", "2026-11-30"));
        assert!(!is_valid_period_key("weekly", "2026-12-02"));
        assert!(!is_valid_period_key("none", ""));
    }

    #[test]
    fn add_days_crosses_month_and_year_bounds() {
        assert_eq!(d("2026-12-31").add_days(1), d("2027-01-01"));
        assert_eq!(d("2026-01-01").add_days(-1), d("2025-12-31"));
        assert_eq!(d("2024-02-28").add_days(1), d("2024-02-29"));
        assert_eq!(d("2026-02-28").add_days(1), d("2026-03-01"));
        assert_eq!(d("2026-12-02").add_days(0), d("2026-12-02"));
    }

    #[test]
    fn tracker_up_counts_inclusive_of_anchor() {
        // Same day is day 1, not day 0.
        assert_eq!(tracker_up_days(d("2026-12-02"), d("2026-12-02")), 1);
        assert_eq!(tracker_up_days(d("2026-11-30"), d("2026-12-02")), 3);
        // Future anchor must clamp to 0, never wrap into a huge u32.
        assert_eq!(tracker_up_days(d("2026-12-10"), d("2026-12-02")), 0);
    }

    #[test]
    fn tracker_down_clamps_at_zero() {
        assert_eq!(tracker_down_days(d("2026-12-12"), d("2026-12-02")), 10);
        assert_eq!(tracker_down_days(d("2026-12-02"), d("2026-12-02")), 0);
        // Past deadline must clamp to 0, not underflow.
        assert_eq!(tracker_down_days(d("2026-11-01"), d("2026-12-02")), 0);
    }

    #[test]
    fn epoch_9500_days_span_has_no_drift() {
        // Walk a 9500-day window and assert the day-number mapping stays
        // monotonic and roundtrips, catching off-by-one in the era math.
        let mut prev = -1;
        for offset in 0..9500i64 {
            let date = CivilDate::from_day_number(offset);
            assert_eq!(date.to_day_number(), offset, "offset {offset}");
            assert!(date.to_day_number() > prev);
            prev = date.to_day_number();
            assert!(CivilDate::is_valid_ymd(date.year, date.month, date.day));
        }
    }
}
