// i18n.
//
// The dictionary is a JSON asset so that a missing key is a build-time
// question rather than a silent `undefined` in the UI. `zh` and `en` are
// asserted to have identical key sets by `strings.test.mjs`, which is what keeps
// a half-translated release from shipping.

import strings from '../i18n/strings.json' with { type: 'json' };

const FALLBACK_LANG = 'zh';
let currentLang = FALLBACK_LANG;

/** Look up a raw entry (may be a string or a nested object). */
export function raw(key) {
  const table = strings[currentLang] || strings[FALLBACK_LANG];
  return table[key];
}

/**
 * Translate `key`, interpolating `{name}` placeholders from `vars`.
 *
 * A missing key returns the key itself rather than an empty string: the UI
 * shows `monNeedTitle` instead of a blank label, which makes the gap obvious
 * in a screenshot instead of invisible.
 */
export function t(key, vars) {
  const entry = raw(key);
  if (entry === undefined) return key;
  if (typeof entry !== 'string') return entry;
  if (!vars) return entry;
  return entry.replace(/\{(\w+)\}/g, (whole, name) => (
    Object.prototype.hasOwnProperty.call(vars, name) ? String(vars[name]) : whole
  ));
}

/** Set the active language. Unknown codes fall back to `zh`. */
export function setLang(lang) {
  currentLang = strings[lang] ? lang : FALLBACK_LANG;
  return currentLang;
}

/** The active language code. */
export function lang() {
  return currentLang;
}

/** Whether English is active. */
export function isEn() {
  return currentLang === 'en';
}

/** Key sets, exported for the consistency test. */
export function keySets() {
  return Object.fromEntries(
    Object.entries(strings).map(([code, table]) => [code, Object.keys(table).sort()]),
  );
}

/** The whole dictionary, for tests and for the "missing translation" report. */
export function allStrings() {
  return strings;
}
