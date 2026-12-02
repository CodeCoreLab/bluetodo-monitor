// Rendering: task list, sub-steps, image strip, task editor.
//
// Every node here is built with `dom.el`, so user text reaches the document
// through `textContent` and can never be parsed as markup. v1 assembled this
// same list with string concatenation and interpolated `task.id` straight into
// `data-id="..."`, which an imported document could break out of.

import { el, text, icon, replace, append, setVisible } from './dom.js';
import { t } from './i18n.js';
import { imageUrl, isSafeImageName } from '../core/schema.js';
import { parse as parseDate, daysBetween, shortDateLabel } from '../core/date.js';

const ICON_CHECK = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><path d="M20 6.5L9.5 17 4 11.5" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const ICON_CLOCK = '<svg width="10" height="10" viewBox="0 0 24 24" fill="none"><circle cx="12" cy="12" r="8.4" stroke="currentColor" stroke-width="1.9"/><path d="M12 7.6V12l3 1.8" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>';
const ICON_SUBLIST = '<svg width="10" height="10" viewBox="0 0 24 24" fill="none"><path d="M9 6h11M9 12h11M9 18h11M4.6 6h.01M4.6 12h.01M4.6 18h.01" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/></svg>';
const ICON_CHEV = '<svg width="11" height="11" viewBox="0 0 24 24" fill="none"><path d="M9 5l7 7-7 7" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const ICON_CLOSE = '<svg width="10" height="10" viewBox="0 0 24 24" fill="none"><path d="M6 6l12 12M18 6L6 18" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/></svg>';
const ICON_IMAGE = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><rect x="3.5" y="4.5" width="17" height="15" rx="3" stroke="currentColor" stroke-width="1.8"/><circle cx="9" cy="10" r="1.6" fill="currentColor"/><path d="M4.5 17l4.6-4.4 3.2 3 3-2.6 3.2 3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const ICON_SUBADD = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><path d="M4 20h16" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" opacity=".45"/></svg>';
const ICON_PENCIL = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><path d="M4 20l.9-4.2L16.4 4.3a2 2 0 012.8 0l.5.5a2 2 0 010 2.8L8.2 19.1 4 20z" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/></svg>';
const ICON_ARCHIVE = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><rect x="3.5" y="4.5" width="17" height="4.4" rx="1.6" stroke="currentColor" stroke-width="1.8"/><path d="M5.2 9v9.3a1.7 1.7 0 001.7 1.7h10.2a1.7 1.7 0 001.7-1.7V9" stroke="currentColor" stroke-width="1.8"/><path d="M10 13h4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>';
const ICON_TRASH = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none"><path d="M4.5 7h15M9.5 7V5.2a1.2 1.2 0 011.2-1.2h2.6a1.2 1.2 0 011.2 1.2V7" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M6.4 7l.8 12a1.6 1.6 0 001.6 1.5h6.4a1.6 1.6 0 001.6-1.5l.8-12" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>';

/** UI state the renderer needs but that is not part of the document. */
export const view = {
  /** Ids of tasks whose sub-steps are open. */
  expanded: new Set(),
  /** `{ taskId, title, due, tags }` while the task editor is open, else `null`. */
  editor: null,
  /** `{ taskId, subId }` while a sub-step title is being edited. */
  editingSub: null,
  /** Task id awaiting a new sub-step, else `null`. */
  addingSubFor: null,
  /** Whether a finished task is still inside its undo window. */
  canUndoArchive: false,
};

/** Reset transient view state, e.g. after adopting a new document. */
export function resetView() {
  view.expanded.clear();
  view.editor = null;
  view.editingSub = null;
  view.addingSubFor = null;
}

/** Whether `task` is past its due date and still open. */
export function isOverdue(task, today) {
  if (!task.due || task.done) return false;
  const due = parseDate(task.due);
  if (!due) return false;
  return daysBetween(today, due) < 0;
}

/** Human label for a due date: `Today`, `3d`, or `MM/DD`. */
export function dueLabel(task, today) {
  const due = parseDate(task.due);
  if (!due) return '';
  const delta = daysBetween(today, due);
  if (delta === 0) return t('dueToday');
  if (delta === 1) return t('dueTomorrow');
  if (delta === -1) return t('dueYesterday');
  return shortDateLabel(task.due);
}

function resolveTag(doc, id) {
  return doc.tags.find((tag) => tag.id === id) || null;
}

/** One tag pill. */
function tagPill(tag) {
  return el('span', { class: `tag tag-${tag.color}` }, [
    el('span', { class: 'd' }),
    text('span', tag.name),
  ]);
}

/**
 * Attachment strip for one task.
 *
 * `file` is validated before it becomes a URL: the host rejects traversal, but
 * building a `btimg://` URL from `../x` would still ask it to, and a rejected
 * request is a broken image in the UI.
 */
function imageStrip(task, handlers) {
  if (!task.images.length) return null;
  return el('div', { class: 'imgs' }, task.images.map((image) => {
    if (!isSafeImageName(image.file)) return null;
    return el('div', { class: 'thumb', dataset: { file: image.file } }, [
      el('img', {
        src: imageUrl(image.file),
        alt: image.name,
        loading: 'lazy',
        attrs: { draggable: 'true' },
        on: { click: () => handlers.onOpenImage(image.file) },
      }),
      el('button', {
        class: 'thumbdel',
        type: 'button',
        attrs: { 'aria-label': t('del') },
        html: ICON_CLOSE,
        on: {
          click: (event) => {
            event.stopPropagation();
            handlers.onDeleteImage(task.id, image.file);
          },
        },
      }),
    ]);
  }));
}

/** Sub-step list, including the inline "add" row. */
function subList(task, locked, handlers) {
  const rows = task.subs.map((sub) => {
    const editing = view.editingSub
      && view.editingSub.taskId === task.id
      && view.editingSub.subId === sub.id;
    const check = el('button', {
      class: `check${sub.done ? ' done' : ''}`,
      type: 'button',
      attrs: { 'aria-label': t(sub.done ? 'markTodo' : 'markDone') },
      on: { click: () => handlers.onToggleSub(task.id, sub.id) },
    });
    if (sub.done) check.innerHTML = ICON_CHECK;

    const body = editing
      ? el('input', {
          class: 'sub-edit',
          id: 'subEdit',
          maxlength: 200,
          value: sub.title,
          on: {
            keydown: (event) => {
              if (event.key === 'Enter') handlers.onCommitSub(sub.title);
              else if (event.key === 'Escape') handlers.onCancelSub();
            },
            blur: (event) => handlers.onCommitSub(event.target.value),
          },
        })
      : el('span', {
          class: 'st',
          dataset: { act: 'subedit' },
          text: sub.title,
          on: { click: () => handlers.onStartSubEdit(task.id, sub.id) },
        });

    return el('div', { class: `subtask${sub.done ? ' done' : ''}`, dataset: { sub: sub.id } }, [
      check,
      body,
      locked ? null : el('button', {
        class: 'subdel',
        type: 'button',
        attrs: { 'aria-label': t('subDel') },
        html: ICON_CLOSE,
        on: { click: () => handlers.onDeleteSub(task.id, sub.id) },
      }),
    ]);
  });

  const footer = locked
    ? null
    : el('div', { class: 'subs-foot' }, [
        el('button', {
          class: 'subadd',
          type: 'button',
          on: { click: () => handlers.onAddSub(task.id) },
        }, [text('span', t('subAdd'))]),
        el('button', {
          class: 'subcollapse',
          type: 'button',
          attrs: { title: t('subCollapseTip') },
          text: t('subCollapse'),
          on: { click: () => handlers.onCollapseSubs(task.id) },
        }),
      ]);

  return el('div', { class: 'subs', dataset: { task: task.id } }, [...rows, footer]);
}

/** Inline editor for one task's title, due date and tags. */
function taskEditor(task, doc, handlers) {
  if (!view.editor || view.editor.taskId !== task.id) return null;

  const tagOptions = doc.tags.map((tag) => {
    const on = view.editor.tags.includes(tag.id);
    return el('button', {
      class: `tag-opt tag-${tag.color}${on ? ' on' : ''}`,
      type: 'button',
      dataset: { act: 'edit-tag', tag: tag.id },
      on: { click: () => handlers.onToggleEditorTag(tag.id) },
    }, [el('span', { class: 'd' }), text('span', tag.name)]);
  });

  const titleInput = el('input', {
    type: 'text',
    id: 'editTitle',
    maxlength: 200,
    placeholder: t('editTitlePh'),
    value: view.editor.title,
    on: {
      input: (event) => { view.editor.title = event.target.value; },
      keydown: (event) => {
        if (event.key === 'Enter') handlers.onSaveEditor();
        else if (event.key === 'Escape') handlers.onCancelEditor();
      },
    },
  });

  const dueInput = el('input', {
    type: 'date',
    id: 'editDue',
    value: view.editor.due || '',
    on: { change: (event) => { view.editor.due = event.target.value; } },
  });

  return el('div', { class: 'task-editor', dataset: { editor: task.id } }, [
    el('div', { class: 'task-editor-head', text: t('editHead') }),
    titleInput,
    el('div', { class: 'row' }, [dueInput, el('span', { class: 'hint', text: t('editDueHint') })]),
    doc.tags.length ? el('div', { class: 'tag-select' }, tagOptions) : null,
    el('div', { class: 'editor-actions' }, [
      el('button', {
        class: 'btn ghost',
        type: 'button',
        text: t('cancel'),
        on: { click: () => handlers.onCancelEditor() },
      }),
      el('button', {
        class: 'btn primary',
        type: 'button',
        text: t('save'),
        on: { click: () => handlers.onSaveEditor() },
      }),
    ]),
  ]);
}

/** One task row. */
export function taskRow(task, doc, locked, today, handlers) {
  const open = view.expanded.has(task.id);
  const doneSubs = task.subs.filter((sub) => sub.done).length;
  const overdue = isOverdue(task, today);

  const line1 = el('div', { class: 'line1' }, [
    el('span', {
      class: 't',
      dataset: { act: task.subs.length ? 'expand' : 'none' },
      text: task.title,
      on: task.subs.length
        ? { click: () => handlers.onToggleExpand(task.id) }
        : undefined,
    }),
    ...task.tags.map(resolveTagTagPill(doc)).filter(Boolean),
  ]);

  const line2Parts = [];
  if (task.subs.length) {
    line2Parts.push(el('span', { class: 'sub' }, [
      icon(ICON_SUBLIST, 'ic'),
      text('b', `${doneSubs}/${task.subs.length}`),
      text('span', ` ${t('subCount')}`),
    ]));
  }
  if (task.due && !task.done) {
    if (line2Parts.length) line2Parts.push(el('span', { class: 'sep' }));
    line2Parts.push(el('span', { class: `due${overdue ? ' warn' : ''}` }, [
      icon(ICON_CLOCK, 'ic'),
      text('span', dueLabel(task, today)),
    ]));
  }
  const line2 = line2Parts.length ? el('div', { class: 'line2' }, line2Parts) : null;

  const actions = locked ? null : el('div', { class: 'actions' }, [
    actionButton('image', t('actImg'), ICON_IMAGE, () => handlers.onPickImage(task.id)),
    actionButton('addsub', t('actSub'), ICON_SUBADD, () => handlers.onAddSub(task.id)),
    actionButton('edit', t('actEdit'), ICON_PENCIL, () => handlers.onOpenEditor(task.id)),
    actionButton('archive', t('actArchive'), ICON_ARCHIVE, () => handlers.onArchive(task.id)),
    actionButton('delete', t('actDel'), ICON_TRASH, () => handlers.onDelete(task.id)),
  ]);

  const chev = task.subs.length
    ? el('button', {
        class: `chev${open ? ' open' : ''}`,
        type: 'button',
        attrs: { 'aria-label': t('actExpandSubs'), 'aria-expanded': String(open) },
        html: ICON_CHEV,
        on: { click: () => handlers.onToggleExpand(task.id) },
      })
    : null;

  const check = el('button', {
    class: `check${task.done ? ' done' : ''}`,
    type: 'button',
    attrs: { 'aria-label': t(task.done ? 'markTodo' : 'markDone') },
    on: { click: () => handlers.onToggleTask(task.id) },
  });
  if (task.done) check.innerHTML = ICON_CHECK;

  const cls = [
    'task',
    task.done ? 'done' : '',
    task.subs.length ? 'expandable' : '',
    view.editor && view.editor.taskId === task.id ? 'editing' : '',
  ].filter(Boolean).join(' ');

  const wrapper = el('div', { class: cls, dataset: { id: task.id } }, [
    check,
    el('div', { class: 'body' }, [line1, line2, imageStrip(task, handlers)]),
    actions,
    chev,
  ]);

  // The sub-step list and editor are siblings in v1's markup, so mirror that.
  const frag = el('div', { class: 'taskwrap', dataset: { wrap: task.id } }, [wrapper]);
  if (open && task.subs.length) frag.append(subList(task, locked, handlers));
  const editor = taskEditor(task, doc, handlers);
  if (editor) frag.append(editor);
  return frag;
}

function actionButton(act, label, markup, handler) {
  return el('button', {
    class: 'iconbtn',
    type: 'button',
    dataset: { act },
    attrs: { title: label, 'aria-label': label },
    html: markup,
    on: { click: handler },
  });
}

function resolveTagTagPill(doc) {
  return (id) => {
    const tag = resolveTag(doc, id);
    return tag ? tagPill(tag) : null;
  };
}

/** Empty-state art for the list. */
export function emptyState(kind) {
  const heading = kind === 'filtered' ? t('emptyFiltered') : t('emptyTodo');
  const hint = kind === 'filtered' ? t('emptyFilteredHint') : t('emptyTodoHint');
  const art = el('div', { class: 'art' });
  art.innerHTML = '<svg viewBox="0 0 96 96" fill="none">'
    + '<rect x="18" y="14" width="60" height="70" rx="12" fill="#F2F7FF" stroke="#DCE8FB" stroke-width="2"/>'
    + '<rect x="34" y="8" width="28" height="13" rx="6" fill="#DCE9FF" stroke="#C9DCFA" stroke-width="2"/>'
    + '<circle cx="48" cy="52" r="17" fill="#DCE9FF"/>'
    + '<path d="M40 52l6 6 12-13" stroke="#2563EB" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round"/>'
    + '<path d="M30 78h36" stroke="#DCE8FB" stroke-width="3" stroke-linecap="round"/>'
    + '</svg>';
  return el('div', { class: 'empty' }, [
    art,
    text('b', heading),
    text('p', hint),
  ]);
}

/** Render the whole list into `container`. */
export function renderList(container, doc, today, handlers) {
  const locked = doc.locked;
  const visible = visibleTasks(doc);

  if (visible.length === 0) {
    const kind = doc.filter !== 'all' ? 'filtered' : 'todo';
    replace(container, [emptyState(kind)]);
    return;
  }

  replace(container, visible.map((task) => taskRow(task, doc, locked, today, handlers)));
}

/** Tasks the current filter and `showDone` setting admit, in document order. */
export function visibleTasks(doc) {
  return doc.tasks.filter((task) => {
    if (task.archived) return false;
    if (!doc.showDone && task.done) return false;
    if (doc.filter === 'all') return true;
    if (doc.filter === 'open') return !task.done;
    if (doc.filter === 'done') return task.done;
    return task.tags.includes(doc.filter);
  });
}

/** Progress numbers for the footer. */
export function progress(doc) {
  const live = doc.tasks.filter((task) => !task.archived);
  const done = live.filter((task) => task.done).length;
  return { done, total: live.length };
}
