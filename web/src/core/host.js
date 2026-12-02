// Typed client for the host's JSON-envelope IPC.
//
// v1 spoke in string prefixes (`save:<json>`, `image-picked:<id>|<json>`,
// `resize-edge:n`, ...). Three things were wrong with that and are fixed here:
//
// 1. **A `|` inside a payload shifted the boundary.** Arguments are now JSON,
//    so no delimiter can appear inside a value.
// 2. **There was no request/response correlation.** Every call carries an id
//    and the host echoes it back, so a late reply to an abandoned request is
//    dropped instead of being applied to the wrong call.
// 3. **Errors were invisible.** The host returned nothing on failure, so the UI
//    showed the new value while the disk still held the old one. Every reply is
//    now an envelope with `ok`, a stable `code` and a `retryable` hint.

const HOST_EVENT = 'bluetodo://host-event';

/** Commands the host exposes. Kept in one place so typos fail loudly. */
export const CMD = {
  bootstrap: 'state_bootstrap',
  save: 'store_save',
  tick: 'store_tick',
  status: 'state_status',
  export: 'state_export',
  import: 'state_import',
  mediaImport: 'media_import',
  mediaPaste: 'media_paste',
  mediaDelete: 'media_delete',
  mediaPrune: 'media_prune',
  mediaResolve: 'media_resolve',
  beginResize: 'window_begin_resize',
  beginDrag: 'window_begin_drag',
  setGeometry: 'window_set_geometry',
  setCompact: 'window_set_compact',
  setTopmost: 'window_set_topmost',
  minimize: 'window_minimize',
  toggleLock: 'window_toggle_lock',
  quit: 'app_quit',
  openDataDir: 'app_open_data_dir',
  chooseDataDir: 'app_choose_data_dir',
};

/**
 * Call a host command.
 *
 * Returns the envelope as-is rather than throwing: a failed save must reach the
 * caller with its `retryable` flag intact so the save loop can decide whether
 * to back off or surface a permanent error.
 */
export async function invoke(cmd, args = {}) {
  const invokeFn = globalThis.__TAURI__?.core?.invoke;
  if (typeof invokeFn !== 'function') {
    // Running in a plain browser (tests, `npm run dev`): report it as a
    // transport failure instead of a silent no-op.
    return { id: cmd, ok: false, code: 'E_NO_HOST', message: 'host bridge unavailable', retryable: false };
  }
  try {
    const reply = await invokeFn(cmd, args);
    if (!reply || typeof reply !== 'object') {
      return { id: cmd, ok: false, code: 'E_BAD_REPLY', message: 'host returned no envelope', retryable: false };
    }
    return reply;
  } catch (error) {
    return {
      id: cmd,
      ok: false,
      code: 'E_TRANSPORT',
      message: String(error && error.message ? error.message : error),
      retryable: true,
    };
  }
}

/** Subscribe to host-pushed events (`state-changed`, `hotkey-lock`, ...). */
export async function onHostEvent(handler) {
  const listenFn = globalThis.__TAURI__?.event?.listen;
  if (typeof listenFn !== 'function') return () => {};
  const unlisten = await listenFn(HOST_EVENT, (event) => {
    const payload = event && event.payload;
    if (payload && typeof payload === 'object' && typeof payload.event === 'string') {
      handler(payload.event, payload.data);
    }
  });
  return typeof unlisten === 'function' ? unlisten : () => {};
}

/**
 * Monotonic request ids.
 *
 * A counter (not a random string) keeps replies orderable in the log and makes
 * "this reply is for a request I already gave up on" trivial to spot.
 */
let nextRequestId = 1;

/** Format the request id the host expects: `[A-Za-z0-9_-]{1,40}`. */
export function requestId(prefix = 'r') {
  const id = `${prefix}${nextRequestId}`;
  nextRequestId += 1;
  return id;
}

// ---------------------------------------------------------------------------
// Command wrappers. Each one exists so call sites never hand-write a command
// string or a payload shape.
// ---------------------------------------------------------------------------

/** Fetch the document plus host capabilities. */
export function bootstrap() {
  return invoke(CMD.bootstrap);
}

/**
 * Persist a document. `rev` must be the revision the caller believes is
 * current; the host rejects stale writes rather than letting them win.
 */
export function save(state, rev) {
  return invoke(CMD.save, { id: requestId('save'), payload: { state, rev } });
}

/** Run the rollover pass (goals, auto-archive) against the live document. */
export function tick() {
  return invoke(CMD.tick, { id: requestId('tick') });
}

/** Save health, for the persistent warning in the footer. */
export function status() {
  return invoke(CMD.status, { id: requestId('status') });
}

/** Write the document to a chosen path. */
export function exportState(path) {
  return invoke(CMD.export, { id: requestId('exp'), path });
}

/** Replace the document from a chosen path. */
export function importState(path) {
  return invoke(CMD.import, { id: requestId('imp'), path });
}

/** Copy a file into the attachments directory. */
export function importImage(path, w, h) {
  return invoke(CMD.mediaImport, { id: requestId('img'), payload: { path, w, h } });
}

/** Store clipboard bytes as an attachment. */
export function pasteImage(path, w, h) {
  return invoke(CMD.mediaPaste, { id: requestId('pst'), payload: { path, w, h } });
}

/** Delete one attachment by bare file name. */
export function deleteImage(name) {
  return invoke(CMD.mediaDelete, { id: requestId('del'), name });
}

/** Remove every attachment the document no longer references. */
export function pruneImages() {
  return invoke(CMD.mediaPrune, { id: requestId('prn') });
}

/** Begin a native resize drag from a window edge. */
export function beginResize(dir) {
  return invoke(CMD.beginResize, { id: requestId('rsz'), payload: { dir } });
}

/** Begin a native move drag. */
export function beginDrag() {
  return invoke(CMD.beginDrag, { id: requestId('drg') });
}

/** Persist logical window geometry. */
export function setGeometry(payload) {
  return invoke(CMD.setGeometry, { id: requestId('geo'), payload });
}

/** Switch to/from the compact bar. */
export function setCompact(enable, fontSize) {
  return invoke(CMD.setCompact, { id: requestId('cmp'), enable, fontSize });
}

/** Toggle always-on-top. */
export function setTopmost(enable) {
  return invoke(CMD.setTopmost, { id: requestId('top'), enable });
}

/** Minimise to the tray. */
export function minimize() {
  return invoke(CMD.minimize, { id: requestId('min') });
}

/** Flip the editing lock. */
export function toggleLock() {
  return invoke(CMD.toggleLock, { id: requestId('lck') });
}

/** Quit the application. */
export function quit() {
  return invoke(CMD.quit, { id: requestId('qit') });
}

/** Reveal the data directory in the file manager. */
export function openDataDir() {
  return invoke(CMD.openDataDir, { id: requestId('odd') });
}

/** Point the store at another data directory. */
export function chooseDataDir(path) {
  return invoke(CMD.chooseDataDir, { id: requestId('cdd'), path });
}
