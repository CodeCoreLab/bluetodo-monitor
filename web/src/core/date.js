// Calendar arithmetic for the UI.
//
// Mirrors `bluetodo_core::date` exactly: the same civil-date arithmetic, the
// same period keys, the same tracker day counts. Keeping the two in lockstep
// matters because the host re-derives rollovers from the same keys — a front
// end that computed "this week" differently would archive the wrong period.
//
// All functions are pure and take/return either an ISO string (`YYYY-MM-DD`) or
// a `{y, m, d}` record. No `Date` objects escape this module: `Date` is
// timezone-sensitive, which is exactly the class of bug we are avoiding.

/** Days in `month` (1-12) of `year`. */
export function daysInMonth(year, month) {
  if (month === 2) {
    const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
    return leap ? 29 : 28;
  }
  return [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
}

/** Whether `year`/`month`/`day` is a real calendar date. */
export function isValidYmd(year, month, day) {
  return (
    Number.isInteger(year) &&
    Number.isInteger(month) &&
    Number.isInteger(day) &&
    month >= 1 &&
    month <= 12 &&
    day >= 1 &&
    day <= daysInMonth(year, month)
  );
}

/** Parse `YYYY-MM-DD` into `{y, m, d}`, or `null` when not a real date. */
export function parse(iso) {
  if (typeof iso !== 'string' || iso.length !== 10) return null;
  if (iso[4] !== '-' || iso[7] !== '-') return null;
  const y = Number(iso.slice(0, 4));
  const m = Number(iso.slice(5, 7));
  const d = Number(iso.slice(8, 10));
  if (!Number.isInteger(y) || !Number.isInteger(m) || !Number.isInteger(d)) return null;
  if (!isValidYmd(y, m, d)) return null;
  return { y, m, d };
}

/** Format `{y, m, d}` as `YYYY-MM-DD`. */
export function format(date) {
  const p2 = (n) => (n < 10 ? `0${n}` : `${n}`);
  const p4 = (n) => String(n).padStart(4, '0');
  return `${p4(date.y)}-${p2(date.m)}-${p2(date.d)}`;
}

/**
 * Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
 *
 * Implemented arithmetically rather than via `Date` so the result cannot shift
 * with the local timezone or DST.
 */
export function toDayNumber(date) {
  const y = date.m <= 2 ? date.y - 1 : date.y;
  const era = Math.floor((y >= 0 ? y : y - 399) / 400);
  const yoe = y - era * 400;
  const mp = (date.m + 9) % 12;
  const doy = Math.floor((153 * mp + 2) / 5) + date.d - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}

/** Inverse of {@link toDayNumber}. */
export function fromDayNumber(dayNumber) {
  const z = dayNumber + 719468;
  const era = Math.floor((z >= 0 ? z : z - 146096) / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const y = yoe + era * 400;
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const m = mp < 10 ? mp + 3 : mp - 9;
  return { y: m <= 2 ? y + 1 : y, m, d };
}

/** ISO weekday: Monday = 1 ... Sunday = 7. */
export function isoWeekday(date) {
  // 1970-01-01 was a Thursday (4).
  const wd = ((toDayNumber(date) + 3) % 7 + 7) % 7 + 1;
  return wd;
}

/** Shift `date` by `delta` days. */
export function addDays(date, delta) {
  return fromDayNumber(toDayNumber(date) + delta);
}

/** Monday of the week containing `date`. */
export function mondayOfWeek(date) {
  return addDays(date, -(isoWeekday(date) - 1));
}

/** First day of the month containing `date`. */
export function firstOfMonth(date) {
  return { y: date.y, m: date.m, d: 1 };
}

/** Whole days from `a` to `b`; positive when `b` is later. */
export function daysBetween(a, b) {
  return toDayNumber(b) - toDayNumber(a);
}

/** Today in the host's local timezone, as `YYYY-MM-DD`. */
export function todayIso() {
  const now = new Date();
  return format({ y: now.getFullYear(), m: now.getMonth() + 1, d: now.getDate() });
}

/** Period key for a goal cycle, matching `bluetodo_core::date::period_key`. */
export function periodKey(cycle, date) {
  switch (cycle) {
    case 'daily':
      return format(date);
    case 'weekly':
      return format(mondayOfWeek(date));
    case 'monthly':
      return `${String(date.y).padStart(4, '0')}-${String(date.m).padStart(2, '0')}`;
    default:
      return '';
  }
}

/** Whether `key` is syntactically valid for `cycle`. */
export function isValidPeriodKey(cycle, key) {
  if (typeof key !== 'string') return false;
  switch (cycle) {
    case 'daily': {
      const d = parse(key);
      return d !== null;
    }
    case 'weekly': {
      const d = parse(key);
      return d !== null && isoWeekday(d) === 1;
    }
    case 'monthly':
      if (key.length !== 7 || key[4] !== '-') return false;
      return /^\d{4}-(0[1-9]|1[0-2])$/.test(key);
    default:
      return false;
  }
}

/** Up-counting tracker: days elapsed including the anchor day itself. */
export function trackerUpDays(start, today) {
  const delta = daysBetween(start, today);
  return delta < 0 ? 0 : delta + 1;
}

/** Down-counting tracker: days remaining, 0 once the deadline has passed. */
export function trackerDownDays(deadline, today) {
  const delta = daysBetween(today, deadline);
  return delta <= 0 ? 0 : delta;
}

/** Compact `MM-DD` label for a due date, empty when unset or unparseable. */
export function shortDateLabel(iso) {
  const d = parse(iso);
  if (!d) return '';
  return `${d.m}/${d.d}`;
}

/** Month key `YYYY-MM` for a date. */
export function monthKey(date) {
  return `${String(date.y).padStart(4, '0')}-${String(date.m).padStart(2, '0')}`;
}

/** Parse `YYYY-MM` into `{y, m}`, or `null`. */
export function parseMonthKey(key) {
  if (typeof key !== 'string' || !/^\d{4}-(0[1-9]|1[0-2])$/.test(key)) return null;
  return { y: Number(key.slice(0, 4)), m: Number(key.slice(5, 7)) };
}

/** Shift a `{y, m}` month cursor by `delta` months. */
export function addMonths(cursor, delta) {
  const total = cursor.y * 12 + (cursor.m - 1) + delta;
  return { y: Math.floor(total / 12), m: (total % 12 + 12) % 12 + 1 };
}
