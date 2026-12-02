// Escaping and document normalisation for the UI.
//
// The v1 front end built task markup by string concatenation and escaped only
// the task title, leaving `data-id="${task.id}"` raw. A task id is attacker
// controlled in one realistic scenario — an imported or hand-edited
// `todos.json` — and `id = x" autofocus onfocus="alert(1)` then executes.
//
// The structural fix is in `render.js`: markup is built from DOM nodes and
// `textContent`, so no value is ever parsed as HTML. This module keeps `esc()`
// for the few places that must produce an HTML string (attribute values in
// static templates), and makes it the *only* way text reaches markup.

const HTML_ENTITIES = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&#39;',
};

/** Escape a value for interpolation into an HTML text or attribute position. */
export function esc(value) {
  if (value === null || value === undefined) return '';
  return String(value).replace(/[&<>"']/g, (ch) => HTML_ENTITIES[ch]);
}

/** Escape a value for a quoted HTML attribute (same mapping, kept explicit). */
export function escAttr(value) {
  return esc(value);
}

// ---------------------------------------------------------------------------
// Identifier and field validation. Mirrors `bluetodo_core::validate`.
// ---------------------------------------------------------------------------

const MAX_ID_LEN = 40;
const ID_SHAPE = /^[A-Za-z0-9_-]{1,40}$/;

/** Whether `id` is safe to use as an identifier. */
export function isValidId(id) {
  return typeof id === 'string' && ID_SHAPE.test(id);
}

/**
 * Coerce `id` into something valid, deterministically.
 *
 * v1 minted a fresh id whenever validation failed, which broke the link
 * between a task and its sub-tasks/images on reload. Sanitising in place keeps
 * the relationship intact and makes the result stable across runs.
 */
export function sanitizeId(id) {
  if (isValidId(id)) return id;
  const cleaned = String(id ?? '')
    .replace(/[^A-Za-z0-9_-]/g, '')
    .slice(0, MAX_ID_LEN);
  return cleaned.length > 0 ? cleaned : `t${Date.now().toString(36)}`;
}

/** Trim to `max` characters (not bytes, so multi-byte text is not split). */
export function clip(text, max) {
  const s = String(text ?? '');
  return s.length <= max ? s : s.slice(0, max);
}

/** A fresh identifier. `crypto.randomUUID` keeps collisions out of the picture. */
export function newId(prefix = 't') {
  const raw = typeof crypto !== 'undefined' && crypto.randomUUID
    ? crypto.randomUUID().replace(/-/g, '').slice(0, 16)
    : Math.random().toString(36).slice(2, 12);
  return `${prefix}${raw}`;
}

const COLORS = ['blue', 'teal', 'violet', 'amber', 'rose', 'slate'];
const THEMES = ['sky', 'mint', 'sunset', 'lavender', 'sakura', 'midnight'];
const FONT_SIZES = ['small', 'normal', 'large', 'xlarge'];
const GOAL_CYCLES = ['daily', 'weekly', 'monthly', 'none'];

/** Coerce to one of `allowed`, falling back to `fallback`. */
export function oneOf(value, allowed, fallback) {
  return allowed.includes(value) ? value : fallback;
}

/** Whether `name` is a safe bare file name for an attachment. */
export function isSafeImageName(name) {
  if (typeof name !== 'string' || name.length === 0 || name.length > 128) return false;
  if (name.includes('..') || name.includes('/') || name.includes('\\')) return false;
  return /^[A-Za-z0-9._-]+$/.test(name);
}

/** `imageFileName` → URL served by the host's `btimg:` protocol. */
export function imageUrl(file) {
  if (!isSafeImageName(file)) return '';
  // The host registers `btimg://` and expects the bare name as the path.
  return `btimg://localhost/${encodeURIComponent(file)}`;
}

export { COLORS, THEMES, FONT_SIZES, GOAL_CYCLES };

/** Keys a payload must share with the real document to be accepted as one. */
export const DOCUMENT_KEYS = [
  'v', 'stateRev', 'lang', 'tags', 'tasks', 'filter', 'locked', 'showDone',
  'addTag', 'fontSize', 'layoutMode', 'activeTab', 'theme', 'splitRatio',
  'compactPin', 'weekReview', 'closeAction', 'monitorsCollapsed',
  'onboardingDone', 'autoCheckUpdate', 'goalMonitor', 'trackerMonitor',
  'autoArchive',
];

/**
 * Whether `value` looks like a BlueTodo document.
 *
 * Mirrors `bluetodo_core::validate::is_document_shaped`: every field in `State`
 * has a default, so serde accepts any object at all. Without this check a
 * client bug that posted `{}` would overwrite the user's data with an empty
 * document.
 */
export function isDocumentShaped(value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  return DOCUMENT_KEYS.some((key) => Object.prototype.hasOwnProperty.call(value, key));
}

/** Default tag set for a language, matching the host's first-run seeding. */
export function defaultTags(lang) {
  return lang === 'en'
    ? [
        { id: 'work', name: 'Work', color: 'blue' },
        { id: 'life', name: 'Life', color: 'teal' },
        { id: 'study', name: 'Study', color: 'violet' },
      ]
    : [
        { id: 'work', name: '工作', color: 'blue' },
        { id: 'life', name: '生活', color: 'teal' },
        { id: 'study', name: '学习', color: 'violet' },
      ];
}

/** A document with every field at its documented default. */
export function defaultState(lang = 'zh') {
  return {
    v: 2,
    stateRev: 0,
    lang,
    tags: defaultTags(lang),
    tasks: [],
    filter: 'all',
    locked: true,
    showDone: true,
    addTag: '',
    fontSize: 'normal',
    layoutMode: 'split',
    activeTab: 'todo',
    theme: 'sky',
    splitRatio: 0.38,
    compactPin: '',
    weekReview: false,
    closeAction: 'tray',
    monitorsCollapsed: false,
    onboardingDone: false,
    autoCheckUpdate: true,
    goalMonitor: { title: '', collapsed: false, items: [], history: [] },
    trackerMonitor: { title: '', collapsed: false, archivedCollapsed: false, items: [] },
    autoArchive: { enabled: false, day: 1, time: '00:00', lastCycle: '' },
  };
}

/**
 * Normalise an untrusted document into the current shape.
 *
 * The host already sanitises on save and on load, so this is *not* the security
 * boundary — it exists so the UI never has to guard against `undefined` while
 * rendering. Anything structurally wrong is replaced with the default rather
 * than thrown, because a partially-damaged document should still open.
 */
export function normalize(input, lang = 'zh') {
  const base = defaultState(lang);
  if (!input || typeof input !== 'object') return base;
  const out = { ...base };

  out.v = Number.isInteger(input.v) ? input.v : base.v;
  out.stateRev = Number.isFinite(input.stateRev) ? input.stateRev : 0;
  out.lang = oneOf(input.lang, ['zh', 'en'], lang);
  out.filter = typeof input.filter === 'string' && input.filter ? input.filter : 'all';
  out.locked = input.locked !== false;
  out.showDone = input.showDone !== false;
  out.addTag = typeof input.addTag === 'string' ? input.addTag : '';
  out.fontSize = oneOf(input.fontSize, FONT_SIZES, 'normal');
  out.layoutMode = oneOf(input.layoutMode, ['split', 'tabs'], 'split');
  out.activeTab = oneOf(input.activeTab, ['todo', 'monitors'], 'todo');
  out.theme = oneOf(input.theme, THEMES, 'sky');
  out.splitRatio = clampRatio(input.splitRatio);
  out.compactPin = oneOf(input.compactPin, ['', 'todo', 'goals', 'trackers'], '');
  out.weekReview = input.weekReview === true;
  out.closeAction = oneOf(input.closeAction, ['tray', 'exit'], 'tray');
  out.monitorsCollapsed = input.monitorsCollapsed === true;
  out.onboardingDone = input.onboardingDone === true;
  out.autoCheckUpdate = input.autoCheckUpdate !== false;

  out.tags = normalizeTags(input.tags);
  out.tasks = normalizeTasks(input.tasks, out.tags);
  out.goalMonitor = normalizeGoalMonitor(input.goalMonitor);
  out.trackerMonitor = normalizeTrackerMonitor(input.trackerMonitor);
  out.autoArchive = normalizeAutoArchive(input.autoArchive);
  return out;
}

/** Clamp the monitors-pane height share into the documented 0.25..=0.72. */
export function clampRatio(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return 0.38;
  return Math.min(0.72, Math.max(0.25, n));
}

function normalizeTags(input) {
  if (!Array.isArray(input)) return [];
  const seen = new Set();
  const out = [];
  for (const raw of input) {
    if (!raw || typeof raw !== 'object') continue;
    const id = sanitizeId(raw.id);
    if (seen.has(id)) continue;
    seen.add(id);
    out.push({
      id,
      name: clip(raw.name ?? '', 20) || id,
      color: oneOf(raw.color, COLORS, 'blue'),
    });
  }
  return out;
}

function normalizeTasks(input, tags) {
  if (!Array.isArray(input)) return [];
  const tagIds = new Set(tags.map((t) => t.id));
  const seen = new Set();
  const out = [];
  for (const raw of input) {
    if (!raw || typeof raw !== 'object') continue;
    // A duplicate id would make `data-id` ambiguous and break every handler.
    const id = ensureUnique(sanitizeId(raw.id), seen);
    seen.add(id);
    const images = Array.isArray(raw.images)
      ? raw.images
          .filter((img) => img && typeof img === 'object' && isSafeImageName(img.file))
          .slice(0, 30)
          .map((img) => ({
            id: sanitizeId(img.id),
            file: img.file,
            name: clip(img.name ?? img.file, 120),
            w: Math.max(0, Math.trunc(Number(img.w) || 0)),
            h: Math.max(0, Math.trunc(Number(img.h) || 0)),
          }))
      : [];
    const subs = Array.isArray(raw.subs)
      ? raw.subs
          .filter((s) => s && typeof s === 'object')
          .map((s) => ({
            id: sanitizeId(s.id),
            title: clip(s.title ?? '', 200),
            done: s.done === true,
          }))
      : [];
    out.push({
      id,
      title: clip(raw.title ?? '', 200),
      done: raw.done === true,
      tags: Array.isArray(raw.tags) ? raw.tags.filter((t) => tagIds.has(t)) : [],
      subs,
      images,
      due: typeof raw.due === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(raw.due) ? raw.due : '',
      createdAt: Math.trunc(Number(raw.createdAt) || 0),
      doneAt: Math.trunc(Number(raw.doneAt) || 0),
      archived: raw.archived === true,
      archivedAt: Number.isFinite(raw.archivedAt) ? Math.trunc(raw.archivedAt) : null,
    });
  }
  return out;
}

function ensureUnique(id, seen) {
  if (!seen.has(id)) return id;
  let n = 2;
  while (seen.has(`${id}_${n}`)) n += 1;
  return `${id}_${n}`;
}

function normalizeGoalMonitor(input) {
  const base = { title: '', collapsed: false, items: [], history: [] };
  if (!input || typeof input !== 'object') return base;
  const items = Array.isArray(input.items)
    ? input.items
        .filter((g) => g && typeof g === 'object')
        .slice(0, 20)
        .map((g) => ({
          id: sanitizeId(g.id),
          label: clip(g.label ?? '', 24),
          category: clip(g.category ?? '', 16),
          color: oneOf(g.color, COLORS, 'blue'),
          unit: clip(g.unit ?? '', 8),
          step: Math.max(1, Math.trunc(Number(g.step) || 1)),
          count: Math.max(0, Math.trunc(Number(g.count) || 0)),
          target: Math.max(1, Math.trunc(Number(g.target) || 1)),
          cycle: oneOf(g.cycle, GOAL_CYCLES, 'daily'),
          lastPeriod: typeof g.lastPeriod === 'string' ? g.lastPeriod : '',
        }))
    : [];
  const history = Array.isArray(input.history)
    ? input.history
        .filter((h) => h && typeof h === 'object')
        .slice(-90)
        .map((h) => ({
          cycle: oneOf(h.cycle, ['daily', 'weekly', 'monthly'], 'daily'),
          period: typeof h.period === 'string' ? h.period : '',
          items: Array.isArray(h.items)
            ? h.items
                .filter((i) => i && typeof i === 'object')
                .map((i) => ({
                  id: sanitizeId(i.id),
                  label: clip(i.label ?? '', 24),
                  category: clip(i.category ?? '', 16),
                  color: oneOf(i.color, COLORS, 'blue'),
                  unit: clip(i.unit ?? '', 8),
                  step: Math.max(1, Math.trunc(Number(i.step) || 1)),
                  count: Math.max(0, Math.trunc(Number(i.count) || 0)),
                  target: Math.max(1, Math.trunc(Number(i.target) || 1)),
                  cycle: oneOf(i.cycle, GOAL_CYCLES, 'daily'),
                }))
            : [],
        }))
    : [];
  return {
    title: clip(input.title ?? '', 20),
    collapsed: input.collapsed === true,
    items,
    history,
  };
}

function normalizeTrackerMonitor(input) {
  const base = { title: '', collapsed: false, archivedCollapsed: false, items: [] };
  if (!input || typeof input !== 'object') return base;
  const items = Array.isArray(input.items)
    ? input.items
        .filter((t) => t && typeof t === 'object')
        .slice(0, 50)
        .map((t) => ({
          id: sanitizeId(t.id),
          name: clip(t.name ?? '', 40),
          category: clip(t.category ?? '', 16),
          color: oneOf(t.color, COLORS, 'blue'),
          mode: oneOf(t.mode, ['up', 'down'], 'up'),
          date: typeof t.date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(t.date) ? t.date : '',
          status: oneOf(t.status, ['active', 'paused'], 'active'),
          pausedDays: Number.isFinite(t.pausedDays) ? Math.max(0, Math.trunc(t.pausedDays)) : null,
          archived: t.archived === true,
          archivedDays: Number.isFinite(t.archivedDays) ? Math.max(0, Math.trunc(t.archivedDays)) : null,
        }))
    : [];
  return {
    title: clip(input.title ?? '', 20),
    collapsed: input.collapsed === true,
    archivedCollapsed: input.archivedCollapsed === true,
    items,
  };
}

function normalizeAutoArchive(input) {
  const base = { enabled: false, day: 1, time: '00:00', lastCycle: '' };
  if (!input || typeof input !== 'object') return base;
  const day = Math.trunc(Number(input.day));
  return {
    enabled: input.enabled === true,
    day: Number.isFinite(day) ? Math.min(31, Math.max(1, day)) : 1,
    time: /^([01]\d|2[0-3]):[0-5]\d$/.test(input.time) ? input.time : '00:00',
    lastCycle: typeof input.lastCycle === 'string' && /^\d{4}-(0[1-9]|1[0-2])$/.test(input.lastCycle)
      ? input.lastCycle
      : '',
  };
}
