// Document store: single source of truth for the UI, plus the save loop.
//
// The v1 front end called `save()` on every mutation and the host silently
// swallowed failures, so a full disk produced a UI that showed the new value
// while the file on disk still held the old one. This module fixes that by
// tracking three things explicitly:
//
// * `dirty` — mutations exist that are not yet confirmed on disk,
// * `rev` — the revision the host last accepted,
// * `lastError` — the code from the most recent failed save.
//
// The save loop is serialised (one in-flight write at a time, coalescing later
// mutations into the follow-up write) so that two rapid edits cannot produce
// two concurrent renames over the same target.

import { save as saveToHost, status as statusFromHost, tick as tickHost } from './host.js';
import { normalize } from './schema.js';

/**
 * Revision the store believes is on disk.
 *
 * Held outside the document because it is transport metadata, not user data:
 * bumping it must not mark the document dirty.
 */
let revision = 0;
let lastConfirmedRevision = 0;

/** @type {object} */
let doc = normalize({});
let dirty = false;
let saving = false;
let queued = false;
let lastError = null;
let saveTimer = null;

const listeners = new Set();

/** Subscribe to document changes. Returns an unsubscribe function. */
export function subscribe(handler) {
  listeners.add(handler);
  return () => listeners.delete(handler);
}

function emit(reason) {
  for (const handler of listeners) {
    try {
      handler(doc, reason);
    } catch (error) {
      // A broken listener must not stop the others, and must not break saving.
      console.error('listener failed', error);
    }
  }
}

/** The current document. Treat as read-only. */
export function get() {
  return doc;
}

/** Whether unsaved changes exist. */
export function isDirty() {
  return dirty;
}

/** Code from the last failed save, or `null`. */
export function lastSaveError() {
  return lastError;
}

/**
 * Replace the document, e.g. after `bootstrap` or an import.
 *
 * Does *not* mark the document dirty: this is the state the host just told us
 * it has, so writing it back would be a no-op round trip.
 */
export function adopt(next, rev) {
  doc = normalize(next, doc.lang);
  revision = Number.isFinite(rev) ? rev : Number(doc.stateRev) || 0;
  lastConfirmedRevision = revision;
  dirty = false;
  lastError = null;
  emit('adopt');
}

/**
 * Apply a mutation and schedule a save.
 *
 * `mutator` receives the current document and may change it in place; returning
 * a value replaces the document. The save is debounced so that typing a title
 * does not produce one write per keystroke, but `flush()` forces it out.
 */
export function mutate(mutator, reason = 'edit') {
  const result = mutator(doc);
  if (result !== undefined) doc = result;
  dirty = true;
  lastError = null;
  emit(reason);
  scheduleSave();
}

/** Debounce window: long enough to coalesce typing, short enough to feel safe. */
const SAVE_DEBOUNCE_MS = 220;

function scheduleSave() {
  if (saveTimer !== null) clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    saveTimer = null;
    void flush();
  }, SAVE_DEBOUNCE_MS);
}

/**
 * Write the document now.
 *
 * Returns `true` when the host accepted the write. Concurrent callers coalesce:
 * the second call sets `queued` and returns, and the in-flight write starts a
 * follow-up afterwards. That keeps exactly one rename in progress at a time.
 */
export async function flush() {
  if (saveTimer !== null) {
    clearTimeout(saveTimer);
    saveTimer = null;
  }
  if (saving) {
    queued = true;
    return !dirty;
  }
  if (!dirty) return true;

  saving = true;
  const snapshot = doc;
  const nextRev = lastConfirmedRevision + 1;
  const reply = await saveToHost(snapshot, nextRev);
  saving = false;

  if (reply && reply.ok) {
    const acceptedRev = Number(reply.data && reply.data.rev);
    revision = Number.isFinite(acceptedRev) ? acceptedRev : nextRev;
    lastConfirmedRevision = revision;
    // Only clear `dirty` when no mutation landed while the write was in
    // flight; otherwise the document on disk is already stale again.
    if (doc === snapshot) {
      dirty = false;
      lastError = null;
    }
  } else {
    dirty = true;
    lastError = reply ? reply.code : 'E_UNKNOWN';
  }

  if (queued) {
    queued = false;
    if (dirty) void flush();
  }
  return !dirty;
}

/**
 * Retry loop for transient save failures.
 *
 * Only `retryable` codes are retried; a schema error or a media-name rejection
 * would fail identically forever, so retrying it would just burn the battery
 * and hide the real problem behind a spinner.
 */
export async function flushWithRetry(attempts = 5) {
  let delay = 400;
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    const ok = await flush();
    if (ok) return true;
    // A non-retryable failure means retrying cannot help; surface it now.
    if (lastError && !isRetryableCode(lastError)) return false;
    await sleep(delay);
    delay = Math.min(delay * 2, 5000);
  }
  return !dirty;
}

const RETRYABLE_CODES = new Set(['E_STORE_WRITE', 'E_IO', 'E_MEDIA_WRITE']);

/** Mirrors `ErrorCode::is_retryable` on the host. */
export function isRetryableCode(code) {
  return RETRYABLE_CODES.has(code);
}

function sleep(ms) {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

/** Ask the host for save health, e.g. when the window regains focus. */
export async function refreshStatus() {
  const reply = await statusFromHost();
  if (reply && reply.ok && reply.data) {
    if (typeof reply.data.dirty === 'boolean' && !reply.data.dirty) {
      dirty = false;
      lastError = null;
    }
  }
  return reply;
}

/** Run the host's rollover pass and adopt whatever it produced. */
export async function runTick() {
  const reply = await tickHost();
  if (reply && reply.ok && reply.data && reply.data.state) {
    doc = normalize(reply.data.state, doc.lang);
    if (Number.isFinite(reply.data.rev)) {
      revision = reply.data.rev;
      lastConfirmedRevision = revision;
    }
    emit('tick');
  }
  return reply;
}

/** Revision the store believes is current. */
export function currentRevision() {
  return revision;
}
