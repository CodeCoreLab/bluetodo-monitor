// Application entry point.
//
// Wiring only: event handlers mutate `store` and re-render. All rules that can
// be tested without a DOM live in `core/`, all DOM construction lives in `ui/`.
// This file is the only place that knows about both.

import * as host from './core/host.js';
import * as store from './core/store.js';
import * as date from './core/date.js';
import { newId, clip, esc, sanitizeId, imageUrl } from './core/schema.js';
import { setLang, t, lang } from './ui/i18n.js';
import { el, text, replace, setVisible, append } from './ui/dom.js';
import {
  view, resetView, renderList, progress, visibleTasks, dueLabel,
} from './ui/render.js';

/** Host capabilities, filled by `bootstrap`. */
let caps = { resize: false, hotkey: false, tray: false, dialogs: false };

/** Persisted window geometry mirror, so `setGeometry` sends the full record. */
let geometry = { width: 380, height: 680, topmost: true };

/**
 * Whether the window is in compact-bar mode.
 *
 * This is *window* state, not document state: the host keeps it in `window.ini`
 * because it must be restored before any document is loaded. Keeping it out of
 * the document also means a `store.save` cannot clobber it.
 */
let compact = false;

/** Data directory reported by the host, shown in settings. */
let dataDir = '';

/** Hotkey label actually bound by the host, empty when unavailable. */
let hotkeyLabel = '';

/** Revision the host last acknowledged. */
let rev = 0;

/** Elements that are looked up once. */
const dom = {};

/** Locate every element the app touches. */
function cacheDom() {
  const ids = [
    'app', 'titlebar', 'subtitle', 'compactBtn', 'historyBtn', 'pinBtn', 'lockBtn',
    'minBtn', 'closeBtn', 'mainTabs', 'todoPane', 'filters', 'manageTagsBtn',
    'pinTodoSecBtn', 'addbar', 'newTask', 'addTagBtn', 'addImages', 'list',
    'splitResizer', 'monitorsPanel', 'pnum', 'pbar', 'clearDone', 'lockNoteText',
    'settingsBtn', 'compactBar', 'cbTodo', 'cbDone', 'cbExpand', 'settings',
    'settingsBack', 'settingsClose', 'settingsBody', 'history', 'histBack',
    'histClose', 'histSub', 'histPrev', 'histNext', 'histMonthLabel', 'histToday',
    'histTabs', 'histBody', 'toast', 'popover', 'imageViewer', 'imageViewerImg',
    'imageViewerClose', 'confirmDelete', 'confirmCancel', 'confirmOk',
  ];
  for (const id of ids) dom[id] = document.getElementById(id);
}

/** Apply `data-i18n*` attributes in the static markup. */
function applyStaticI18n() {
  for (const node of document.querySelectorAll('[data-i18n]')) {
    node.textContent = t(node.dataset.i18n);
  }
  for (const node of document.querySelectorAll('[data-i18n-title]')) {
    node.title = t(node.dataset.i18nTitle);
  }
  for (const node of document.querySelectorAll('[data-i18n-placeholder]')) {
    node.placeholder = t(node.dataset.i18nPlaceholder);
  }
  for (const node of document.querySelectorAll('[data-i18n-aria]')) {
    node.setAttribute('aria-label', t(node.dataset.i18nAria));
  }
  document.documentElement.lang = lang() === 'en' ? 'en' : 'zh-CN';
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/** Re-render everything that depends on the document. */
function render(reason = 'init') {
  const doc = store.get();
  const today = date.parse(date.todayIso());
  const handlers = listHandlers;

  dom.app.className = doc.locked ? 'locked' : '';
  document.body.classList.toggle('compact', compact);

  setLang(doc.lang);
  applyStaticI18n();

  applyTheme(doc);
  applyFontLevel(doc);
  applySplitRatio(doc);

  renderHeader(doc, today);
  renderFilters(doc);
  renderAddBar(doc);
  renderList(dom.list, doc, today, handlers);
  renderFooter(doc);
  renderCompact(doc);
  renderLockState(doc);
  renderPin(doc);

  if (!dom.settings.hidden) renderSettings(doc);
  if (!dom.history.hidden) renderHistory(doc, today);

  // Keep the caret in the add box across a re-render caused by typing.
  if (reason === 'typing' && document.activeElement !== dom.newTask) return;
}

function applyTheme(doc) {
  document.body.dataset.theme = doc.theme;
}

function applyFontLevel(doc) {
  document.body.dataset.font = doc.fontSize;
}

function applySplitRatio(doc) {
  document.documentElement.style.setProperty('--split-ratio', String(doc.splitRatio));
}

function renderHeader(doc, today) {
  const iso = date.format(today);
  const weekday = today ? date.isoWeekday(today) : 1;
  const names = doc.lang === 'en'
    ? ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun']
    : ['周一', '周二', '周三', '周四', '周五', '周六', '周日'];
  dom.subtitle.textContent = `${iso} ${names[weekday - 1]}`;
}

function renderFilters(doc) {
  const live = doc.tasks.filter((task) => !task.archived);
  const counts = {
    all: live.length,
    open: live.filter((task) => !task.done).length,
    done: live.filter((task) => task.done).length,
  };
  const chips = [
    chip('all', t('allFilter'), counts.all, doc.filter === 'all'),
    chip('open', t('filterOpen'), counts.open, doc.filter === 'open'),
    chip('done', t('filterDone'), counts.done, doc.filter === 'done'),
    ...doc.tags.map((tag) => {
      const n = live.filter((task) => task.tags.includes(tag.id)).length;
      return chip(tag.id, tag.name, n, doc.filter === tag.id, tag.color);
    }),
  ];
  replace(dom.filters, chips);
  dom.pinTodoSecBtn.setAttribute('aria-pressed', String(doc.compactPin === 'todo'));
}

function chip(id, label, count, active, color) {
  return el('button', {
    class: `fchip${active ? ' on' : ''}${color ? ` tag-${color}` : ''}`,
    type: 'button',
    dataset: { filter: id },
    on: { click: () => setFilter(id) },
  }, [color ? el('span', { class: 'd' }) : null, text('span', label), text('b', String(count))]);
}

function renderAddBar(doc) {
  const tag = doc.tags.find((item) => item.id === doc.addTag);
  dom.addTagBtn.textContent = tag ? tag.name : t('tagNone');
  dom.addTagBtn.className = `tagpick${tag ? ` tag-${tag.color}` : ''}`;
}

function renderFooter(doc) {
  const { done, total } = progress(doc);
  dom.pnum.textContent = `${done} / ${total}`;
  dom.pbar.style.width = total > 0 ? `${Math.round((done / total) * 100)}%` : '0%';
  dom.clearDone.disabled = done === 0;
}

function renderCompact(doc) {
  const live = doc.tasks.filter((task) => !task.archived);
  dom.cbTodo.textContent = String(live.filter((task) => !task.done).length);
  dom.cbDone.textContent = String(live.filter((task) => task.done).length);
  setVisible(dom.compactBar, compact);
  setVisible(dom.todoPane, !compact);
  setVisible(dom.monitorsPanel, !compact);
}

function renderLockState(doc) {
  dom.lockBtn.classList.toggle('ghost', !doc.locked);
  dom.lockBtn.textContent = doc.locked ? '' : '';
  dom.lockBtn.attrs = { 'aria-label': doc.locked ? t('lockTitleUnlock') : t('lockTitleLock') };
  dom.lockBtn.setAttribute('aria-label', doc.locked ? t('lockTitleUnlock') : t('lockTitleLock'));
  dom.lockBtn.innerHTML = doc.locked
    ? '<svg width="13" height="13" viewBox="0 0 24 24" fill="none"><rect x="4.5" y="10.5" width="15" height="9.5" rx="2.2" stroke="currentColor" stroke-width="1.9"/><path d="M8 10.5V7.8a4 4 0 018 0v2.7" stroke="currentColor" stroke-width="1.9"/></svg>'
    : '<svg width="13" height="13" viewBox="0 0 24 24" fill="none"><rect x="4.5" y="10.5" width="15" height="9.5" rx="2.2" stroke="currentColor" stroke-width="1.9"/><path d="M8 10.5V7.8a4 4 0 017-2.7" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>';
  // The host reports an empty label when it could not bind the hotkey; the
  // note then must not advertise a shortcut that does nothing.
  dom.lockNoteText.innerHTML = doc.locked
    ? (hotkeyLabel ? t('lockNoteHotkey', { hotkey: hotkeyLabel }) : t('lockNoteNoHotkey'))
    : t('lockNoteUnlocked');
}

function renderPin(doc) {
  dom.pinBtn.classList.toggle('active', geometry.topmost);
}

// ---------------------------------------------------------------------------
// Mutations
// ---------------------------------------------------------------------------

function setFilter(id) {
  store.mutate((doc) => { doc.filter = id; }, 'filter');
}

function addTask() {
  const value = dom.newTask.value.trim();
  if (!value) return;
  const doc = store.get();
  if (doc.locked) {
    toast(t('lockedCannotEdit'));
    return;
  }
  const task = {
    id: newId(),
    title: clip(value, 200),
    done: false,
    tags: doc.addTag ? [doc.addTag] : [],
    subs: [],
    images: [],
    due: '',
    createdAt: Date.now(),
    doneAt: 0,
    archived: false,
    archivedAt: null,
  };
  store.mutate((current) => { current.tasks.unshift(task); }, 'add');
  dom.newTask.value = '';
  render();
}

function toggleTask(id) {
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === id);
    if (!task) return;
    task.done = !task.done;
    task.doneAt = task.done ? Date.now() : 0;
  }, 'toggle');
}

function toggleSub(taskId, subId) {
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === taskId);
    const sub = task && task.subs.find((item) => item.id === subId);
    if (sub) sub.done = !sub.done;
  }, 'sub-toggle');
}

function toggleExpand(id) {
  if (view.expanded.has(id)) view.expanded.delete(id);
  else view.expanded.add(id);
  render();
}

function addSub(taskId) {
  view.expanded.add(taskId);
  view.addingSubFor = taskId;
  const input = window.prompt(t('subNewPh'));
  view.addingSubFor = null;
  if (input === null) return;
  const title = clip(input.trim(), 200);
  if (!title) return;
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === taskId);
    if (task) task.subs.push({ id: newId('s'), title, done: false });
  }, 'sub-add');
}

function startSubEdit(taskId, subId) {
  if (store.get().locked) return;
  view.editingSub = { taskId, subId };
  render();
}

function commitSub(value) {
  if (!view.editingSub) return;
  const { taskId, subId } = view.editingSub;
  view.editingSub = null;
  const title = clip(String(value || '').trim(), 200);
  if (title) {
    store.mutate((doc) => {
      const task = doc.tasks.find((item) => item.id === taskId);
      const sub = task && task.subs.find((item) => item.id === subId);
      if (sub) sub.title = title;
    }, 'sub-edit');
  } else {
    render();
  }
}

function deleteSub(taskId, subId) {
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === taskId);
    if (task) task.subs = task.subs.filter((item) => item.id !== subId);
  }, 'sub-delete');
}

function deleteTask(id) {
  const doc = store.get();
  const task = doc.tasks.find((item) => item.id === id);
  if (!task) return;
  store.mutate((current) => {
    current.tasks = current.tasks.filter((item) => item.id !== id);
  }, 'delete');
  // Drop the attachments the task owned; the host prunes anything unreferenced.
  for (const image of task.images) void host.deleteImage(image.file);
  toast(t('toastDeleted', { name: clip(task.title, 24) }));
}

function archiveTask(id) {
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === id);
    if (!task) return;
    task.archived = true;
    task.archivedAt = Date.now();
    if (!task.done) {
      task.done = true;
      task.doneAt = Date.now();
    }
  }, 'archive');
}

/**
 * Timestamp of the most recent "clear completed" batch, used by the undo
 * action to find the tasks it archived. `null` means nothing to undo.
 */
let lastArchiveStamp = null;

function archiveCompleted() {
  const doc = store.get();
  const victims = doc.tasks.filter((task) => !task.archived && task.done);
  if (!victims.length) return;
  const stamp = Date.now();
  store.mutate((current) => {
    for (const task of current.tasks) {
      if (!task.archived && task.done) {
        task.archived = true;
        task.archivedAt = stamp;
      }
    }
  }, 'archive-done');
  // The undo button resolves the batch by this stamp, so it has to be recorded
  // before the toast is rendered — otherwise undo has nothing to match on.
  lastArchiveStamp = stamp;
  toast(t('toastArchivedBatch', { n: victims.length }), t('undo'), undoArchive);
}

function undoArchive() {
  if (lastArchiveStamp === null) return;
  store.mutate((doc) => {
    for (const task of doc.tasks) {
      if (task.archivedAt === lastArchiveStamp) {
        task.archived = false;
        task.archivedAt = null;
      }
    }
  }, 'undo-archive');
  lastArchiveStamp = null;
}

function openEditor(id) {
  const task = store.get().tasks.find((item) => item.id === id);
  if (!task) return;
  view.editor = { taskId: id, title: task.title, due: task.due, tags: [...task.tags] };
  render();
  const input = document.getElementById('editTitle');
  if (input) input.focus();
}

function toggleEditorTag(tagId) {
  if (!view.editor) return;
  const index = view.editor.tags.indexOf(tagId);
  if (index >= 0) view.editor.tags.splice(index, 1);
  else view.editor.tags.push(tagId);
  render();
}

function saveEditor() {
  if (!view.editor) return;
  const { taskId, title, due, tags } = view.editor;
  view.editor = null;
  const clean = clip(title.trim(), 200);
  store.mutate((doc) => {
    const task = doc.tasks.find((item) => item.id === taskId);
    if (!task) return;
    if (clean) task.title = clean;
    task.due = date.parse(due) ? due : '';
    task.tags = tags.filter((id) => doc.tags.some((tag) => tag.id === id));
  }, 'editor-save');
}

function cancelEditor() {
  view.editor = null;
  render();
}

function updateGeometry(next) {
  geometry = { ...geometry, ...next };
  void host.setGeometry({
    width: geometry.width,
    height: geometry.height,
    x: null,
    y: null,
    topmost: geometry.topmost,
  });
}

function setCompact(enable) {
  compact = enable;
  void host.setCompact(enable, store.get().fontSize);
  render();
}

function toggleTopmost() {
  geometry.topmost = !geometry.topmost;
  void host.setTopmost(geometry.topmost);
  renderPin(store.get());
}

async function toggleLock() {
  const reply = await host.toggleLock();
  if (reply && reply.ok && reply.data) {
    store.mutate((doc) => { doc.locked = reply.data.locked; }, 'lock');
  }
}

function quit() {
  void host.quit();
}

// ---------------------------------------------------------------------------
// Settings / history / tags / toast
// ---------------------------------------------------------------------------

let settingsOpen = false;
let historyOpen = false;
let historyCursor = null;
let historyTab = 'calendar';
let selectedHistoryDay = null;

function openSettings() {
  settingsOpen = true;
  dom.settings.setAttribute('aria-hidden', 'false');
  dom.settings.classList.add('open');
  renderSettings(store.get());
}

function closeSettings() {
  settingsOpen = false;
  dom.settings.setAttribute('aria-hidden', 'true');
  dom.settings.classList.remove('open');
}

function renderSettings(doc) {
  const rows = [
    settingRow(t('setLangTitle'), selectField('lang', doc.lang, [
      ['zh', t('setLangZh')],
      ['en', t('setLangEn')],
    ])),
    settingRow(t('setThemeTitle'), selectField('theme', doc.theme, [
      ['sky', t('themeSky')], ['mint', t('themeMint')], ['sunset', t('themeSunset')],
      ['lavender', t('themeLavender')], ['sakura', t('themeSakura')], ['midnight', t('themeMidnight')],
    ])),
    settingRow(t('setFontTitle'), selectField('fontSize', doc.fontSize, [
      ['small', t('fontSmall')], ['normal', t('fontNormal')],
      ['large', t('fontLarge')], ['xlarge', t('fontXlarge')],
    ])),
    settingRow(t('setLayoutTitle'), selectField('layoutMode', doc.layoutMode, [
      ['split', t('setLayoutSplit')], ['tabs', t('setLayoutTabs')],
    ])),
    settingRow(t('setShowDoneTitle'), checkboxField('showDone', doc.showDone)),
    settingRow(t('setCloseTitle'), selectField('closeAction', doc.closeAction, [
      ['tray', t('closeOptTray')], ['exit', t('closeOptExit')],
    ])),
    settingRow(t('setWeekReviewTitle'), checkboxField('weekReview', doc.weekReview)),
    settingRow(t('setDataDirTitle'), el('div', { class: 'setting-datadir' }, [
      text('code', dataDir || '—'),
      el('button', {
        class: 'btn ghost',
        type: 'button',
        text: t('openDir'),
        on: { click: () => { void host.openDataDir(); } },
      }),
    ])),
  ];
  replace(dom.settingsBody, rows);
}

function settingRow(label, control) {
  return el('div', { class: 'setting-row' }, [
    text('div', label, { class: 'setting-label' }),
    el('div', { class: 'setting-control' }, [control]),
  ]);
}

function selectField(name, value, options) {
  return el('select', {
    dataset: { setting: name },
    on: {
      change: (event) => {
        const next = event.target.value;
        store.mutate((doc) => { doc[name] = next; }, 'setting');
        if (name === 'lang') render();
      },
    },
  }, options.map(([key, label]) => el('option', {
    value: key,
    selected: key === value,
    text: label,
  })));
}

function checkboxField(name, checked) {
  return el('input', {
    type: 'checkbox',
    checked: Boolean(checked),
    dataset: { setting: name },
    on: {
      change: (event) => {
        const next = event.target.checked;
        store.mutate((doc) => { doc[name] = next; }, 'setting');
      },
    },
  });
}

function openHistory() {
  historyOpen = true;
  const today = date.parse(date.todayIso());
  historyCursor = { y: today.y, m: today.m };
  selectedHistoryDay = date.format(today);
  dom.history.setAttribute('aria-hidden', 'false');
  dom.history.classList.add('open');
  renderHistory(store.get(), today);
}

function closeHistory() {
  historyOpen = false;
  dom.history.setAttribute('aria-hidden', 'true');
  dom.history.classList.remove('open');
}

function renderHistory(doc, today) {
  if (!historyCursor) return;
  dom.histMonthLabel.textContent = lang() === 'en'
    ? `${historyCursor.y} / ${historyCursor.m}`
    : `${historyCursor.y} 年 ${historyCursor.m} 月`;
  replace(dom.histBody, historyTab === 'calendar'
    ? calendarView(doc, today)
    : summaryView(doc));
}

function calendarView(doc, today) {
  const cursor = historyCursor;
  const firstDay = { y: cursor.y, m: cursor.m, d: 1 };
  const lead = date.isoWeekday(firstDay) - 1;
  const total = date.daysInMonth(cursor.y, cursor.m);
  const grid = [];

  const weekdays = lang() === 'en'
    ? ['M', 'T', 'W', 'T', 'F', 'S', 'S']
    : ['一', '二', '三', '四', '五', '六', '日'];
  for (const label of weekdays) grid.push(text('div', label, { class: 'hist-wd' }));
  for (let i = 0; i < lead; i += 1) grid.push(el('div', { class: 'hist-cell blank' }));

  const archivedByDay = new Map();
  for (const task of doc.tasks) {
    if (!task.archived || !task.archivedAt) continue;
    const stamp = new Date(task.archivedAt);
    const iso = date.format({ y: stamp.getFullYear(), m: stamp.getMonth() + 1, d: stamp.getDate() });
    archivedByDay.set(iso, (archivedByDay.get(iso) || 0) + 1);
  }

  for (let day = 1; day <= total; day += 1) {
    const iso = date.format({ y: cursor.y, m: cursor.m, d: day });
    const count = archivedByDay.get(iso) || 0;
    grid.push(el('button', {
      class: [
        'hist-cell',
        count ? 'has' : '',
        iso === selectedHistoryDay ? 'on' : '',
        iso === date.format(today) ? 'today' : '',
      ].filter(Boolean).join(' '),
      type: 'button',
      dataset: { day: iso },
      on: {
        click: () => {
          selectedHistoryDay = iso;
          renderHistory(store.get(), date.parse(date.todayIso()));
        },
      },
    }, [text('span', String(day)), count ? text('i', String(count)) : null]));
  }

  const detail = selectedHistoryDay
    ? dayDetail(doc, selectedHistoryDay)
    : el('p', { class: 'hist-hint', text: t('histPickDay') });

  return el('div', { class: 'hist-calendar' }, [
    el('div', { class: 'hist-grid' }, grid),
    detail,
  ]);
}

function dayDetail(doc, iso) {
  const target = date.parse(iso);
  if (!target) return el('p', { class: 'hist-hint', text: t('histPickDay') });
  const rows = doc.tasks.filter((task) => {
    if (!task.archived || !task.archivedAt) return false;
    const stamp = new Date(task.archivedAt);
    return date.format({ y: stamp.getFullYear(), m: stamp.getMonth() + 1, d: stamp.getDate() }) === iso;
  });
  if (!rows.length) return el('p', { class: 'hist-hint', text: t('histNoTasks') });
  return el('div', { class: 'hist-day' }, [
    text('h3', iso),
    ...rows.map((task) => el('div', { class: 'hist-task' }, [
      text('span', task.title),
      el('button', {
        class: 'btn ghost',
        type: 'button',
        text: t('restoreBtn'),
        on: {
          click: () => {
            store.mutate((current) => {
              const target2 = current.tasks.find((item) => item.id === task.id);
              if (target2) {
                target2.archived = false;
                target2.archivedAt = null;
                target2.done = false;
                target2.doneAt = 0;
              }
            }, 'restore');
          },
        },
      }),
    ])),
  ]);
}

function summaryView(doc) {
  const cursor = historyCursor;
  const prefix = `${String(cursor.y).padStart(4, '0')}-${String(cursor.m).padStart(2, '0')}`;
  const tasks = doc.tasks.filter((task) => {
    if (!task.archived) return false;
    if (!task.archivedAt) return false;
    const stamp = new Date(task.archivedAt);
    return date.format({ y: stamp.getFullYear(), m: stamp.getMonth() + 1, d: stamp.getDate() })
      .startsWith(prefix);
  });
  const byTag = new Map();
  for (const task of tasks) {
    for (const id of task.tags) byTag.set(id, (byTag.get(id) || 0) + 1);
  }
  return el('div', { class: 'hist-summary' }, [
    el('div', { class: 'hist-stats' }, [
      statCard(t('histTotal'), String(tasks.length)),
      statCard(t('histTags'), String(byTag.size)),
    ]),
    byTag.size
      ? el('div', { class: 'hist-taglist' }, [...byTag.entries()].map(([id, n]) => {
          const tag = doc.tags.find((item) => item.id === id);
          return el('div', { class: 'hist-tagrow' }, [
            text('span', tag ? tag.name : id),
            text('b', String(n)),
          ]);
        }))
      : el('p', { class: 'hist-hint', text: t('histNoTasks') }),
  ]);
}

function statCard(label, value) {
  return el('div', { class: 'stat-card' }, [text('b', value), text('span', label)]);
}

let toastTimer = null;
let toastAction = null;

function toast(message, actionLabel, action) {
  dom.toast.textContent = '';
  dom.toast.append(text('span', message));
  if (actionLabel && action) {
    toastAction = action;
    dom.toast.append(el('button', {
      class: 'toast-act',
      type: 'button',
      text: actionLabel,
      on: {
        click: () => {
          if (toastAction) toastAction();
          toastAction = null;
          hideToast();
        },
      },
    }));
  } else {
    toastAction = null;
  }
  dom.toast.classList.add('show');
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(hideToast, 4200);
}

function hideToast() {
  dom.toast.classList.remove('show');
  toastTimer = null;
  toastAction = null;
}

// ---------------------------------------------------------------------------
// Handlers object handed to the renderer
// ---------------------------------------------------------------------------

const listHandlers = {
  onToggleTask: toggleTask,
  onToggleSub: toggleSub,
  onToggleExpand: toggleExpand,
  onAddSub: addSub,
  onCollapseSubs: (id) => { view.expanded.delete(id); render(); },
  onStartSubEdit: startSubEdit,
  onCommitSub: commitSub,
  onCancelSub: () => { view.editingSub = null; render(); },
  onDeleteSub: deleteSub,
  onDelete: deleteTask,
  onArchive: archiveTask,
  onOpenEditor: openEditor,
  onToggleEditorTag: toggleEditorTag,
  onSaveEditor: saveEditor,
  onCancelEditor: cancelEditor,
  onOpenImage: (file) => {
    dom.imageViewerImg.src = imageUrl(file);
    dom.imageViewer.setAttribute('aria-hidden', 'false');
    dom.imageViewer.classList.add('open');
  },
  onDeleteImage: (taskId, file) => {
    store.mutate((doc) => {
      const task = doc.tasks.find((item) => item.id === taskId);
      if (task) task.images = task.images.filter((image) => image.file !== file);
    }, 'img-remove');
    void host.deleteImage(file);
  },
  onPickImage: (taskId) => {
    toast(t('imgPickHint'));
  },
};

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

function bindEvents() {
  dom.newTask.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.isComposing) {
      event.preventDefault();
      addTask();
    }
  });

  dom.newTask.addEventListener('input', () => {
    if (dom.newTask.value.length <= 200) return;
    dom.newTask.value = dom.newTask.value.slice(0, 200);
  });

  dom.filters.addEventListener('click', (event) => {
    const button = event.target.closest('[data-filter]');
    if (button) setFilter(button.dataset.filter);
  });

  dom.lockBtn.addEventListener('click', () => { void toggleLock(); });
  dom.pinBtn.addEventListener('click', toggleTopmost);
  dom.compactBtn.addEventListener('click', () => setCompact(true));
  dom.cbExpand.addEventListener('click', () => setCompact(false));
  dom.minBtn.addEventListener('click', () => { void host.minimize(); });
  dom.closeBtn.addEventListener('click', quit);
  dom.clearDone.addEventListener('click', archiveCompleted);

  dom.settingsBtn.addEventListener('click', openSettings);
  dom.settingsBack.addEventListener('click', closeSettings);
  dom.settingsClose.addEventListener('click', closeSettings);

  dom.historyBtn.addEventListener('click', openHistory);
  dom.histBack.addEventListener('click', closeHistory);
  dom.histClose.addEventListener('click', closeHistory);
  dom.histPrev.addEventListener('click', () => {
    historyCursor = date.addMonths(historyCursor, -1);
    renderHistory(store.get(), date.parse(date.todayIso()));
  });
  dom.histNext.addEventListener('click', () => {
    historyCursor = date.addMonths(historyCursor, 1);
    renderHistory(store.get(), date.parse(date.todayIso()));
  });
  dom.histToday.addEventListener('click', () => {
    const today = date.parse(date.todayIso());
    historyCursor = { y: today.y, m: today.m };
    selectedHistoryDay = date.format(today);
    renderHistory(store.get(), today);
  });
  dom.histTabs.addEventListener('click', (event) => {
    const button = event.target.closest('[data-htab]');
    if (!button) return;
    historyTab = button.dataset.htab;
    for (const node of dom.histTabs.querySelectorAll('[data-htab]')) {
      node.classList.toggle('on', node === button);
    }
    renderHistory(store.get(), date.parse(date.todayIso()));
  });

  dom.imageViewerClose.addEventListener('click', () => {
    dom.imageViewer.classList.remove('open');
    dom.imageViewer.setAttribute('aria-hidden', 'true');
    dom.imageViewerImg.src = '';
  });

  // Edge grips: ask the host for a native resize drag instead of tracking the
  // pointer ourselves. That is the whole point of dropping the P/Invoke layer.
  for (const edge of document.querySelectorAll('[data-resize-edge]')) {
    edge.addEventListener('mousedown', (event) => {
      event.preventDefault();
      void host.beginResize(edge.dataset.resizeEdge);
    });
  }

  // A drag anywhere on the title bar that is not a button moves the window.
  dom.titlebar.addEventListener('mousedown', (event) => {
    if (event.button !== 0) return;
    if (event.target.closest('button')) return;
    void host.beginDrag();
  });

  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') {
      if (view.editor) { cancelEditor(); return; }
      if (!dom.imageViewer.hidden && dom.imageViewer.classList.contains('open')) {
        dom.imageViewer.classList.remove('open');
        return;
      }
      if (settingsOpen) { closeSettings(); return; }
      if (historyOpen) { closeHistory(); return; }
    }
  });

  window.addEventListener('beforeunload', () => {
    // Best-effort: the host also saves on tick, but a clean exit should not
    // drop an edit made in the last second.
    void store.flush();
  });
}

// ---------------------------------------------------------------------------
// Start-up
// ---------------------------------------------------------------------------

async function start() {
  cacheDom();
  bindEvents();

  const reply = await host.bootstrap();
  if (!reply || !reply.ok) {
    // Without a host there is no document; show the shell and a real error
    // rather than an empty list that looks like "you have no tasks".
    applyStaticI18n();
    toast(`${t('bootFailed')} ${reply ? reply.code : 'E_NO_HOST'}`);
    return;
  }

  const data = reply.data || {};
  caps = data.caps || caps;
  dataDir = data.dataDir || '';
  hotkeyLabel = data.hotkey || '';
  rev = Number(data.state && data.state.stateRev) || 0;
  geometry.topmost = data.topmost === true;
  compact = data.compact === true;

  store.adopt(data.state, rev);
  store.subscribe(() => render('change'));

  if (caps.resize) document.body.classList.add('can-resize');
  render('boot');

  await host.onHostEvent((event) => {
    if (event === 'hotkey-lock') {
      void toggleLock();
    } else if (event === 'state-changed') {
      void store.refreshStatus();
    } else if (event === 'compact-changed') {
      render();
    }
  });

  // Flush on a timer as well: a crash inside the debounce window would lose the
  // last keystroke otherwise.
  setInterval(() => { void store.flush(); }, 15000);

  exposeTestHandles();
}

/**
 * Expose the store and view state when the page is opened with `?test=1`.
 *
 * The functional test needs to reach the same document the UI mutates, and
 * driving every case through clicks alone would make a broken handler
 * indistinguishable from a broken renderer. Gated behind the query string so a
 * shipped build has no debug surface at all.
 */
function exposeTestHandles() {
  if (!new URLSearchParams(window.location.search).has('test')) return;
  window.__STORE_FOR_TEST__ = store;
  window.__VIEW_FOR_TEST__ = view;
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => { void start(); });
} else {
  void start();
}
