// End-to-end functional test: real Chromium, real DOM, mocked host.
//
// The Rust side already has unit tests for every rule; what this covers is the
// part those cannot reach — that the front end actually wires those rules to
// the DOM, that a click on the checkbox really toggles the task, and that the
// attribute-injection path is gone in the shipped bundle rather than only in
// the source.
//
// The host is mocked at the `window.__TAURI__` boundary, which is exactly the
// seam the production code talks to. So the mock exercises the same envelope
// handling, retry classification and JSON round-trip the real host uses.

// Playwright is resolved through `PLAYWRIGHT_PACKAGE` when set, so the suite
// can use an installation outside this repo's `node_modules` (CI installs it
// normally and leaves the variable unset).
const playwrightSpec = process.env.PLAYWRIGHT_PACKAGE || 'playwright';
const playwrightModule = await import(playwrightSpec);
// A CommonJS build exposes `chromium` on `default`; an ESM build on the
// namespace itself. Accept either so both layouts work.
const { chromium } = playwrightModule.chromium ? playwrightModule : playwrightModule.default;
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { join, extname, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const distDir = join(here, '..', 'web', 'dist');

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
};

/** Serve `web/dist` on an ephemeral port; `file://` would break ESM imports. */
function serve() {
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const path = url.pathname === '/' ? '/index.html' : url.pathname;
    try {
      const body = await readFile(join(distDir, path));
      res.writeHead(200, { 'content-type': MIME[extname(path)] || 'application/octet-stream' });
      res.end(body);
    } catch {
      res.writeHead(404).end('not found');
    }
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve({ server, port: server.address().port }));
  });
}

/** A scripted stand-in for the Rust host. */
const HOST_MOCK = `
(() => {
  const listeners = new Map();
  const docs = { state: { v: 2, stateRev: 1, lang: 'zh', tags: [
      { id: 'work', name: '工作', color: 'blue' },
      { id: 'life', name: '生活', color: 'teal' },
    ], tasks: [], filter: 'all', locked: false, showDone: true, addTag: '',
    fontSize: 'normal', layoutMode: 'split', activeTab: 'todo', theme: 'sky',
    splitRatio: 0.38, compactPin: '', weekReview: false, closeAction: 'tray',
    monitorsCollapsed: false, onboardingDone: true, autoCheckUpdate: false,
    goalMonitor: { title: '', collapsed: false, items: [], history: [] },
    trackerMonitor: { title: '', collapsed: false, archivedCollapsed: false, items: [] },
    autoArchive: { enabled: false, day: 1, time: '00:00', lastCycle: '' } } };
  const calls = [];
  window.__HOST_CALLS__ = calls;

  function ok(id, data) { return { id, ok: true, data }; }
  function fail(id, code, message, retryable) {
    return { id, ok: false, code, message, retryable: Boolean(retryable) };
  }

  const handlers = {
    state_bootstrap: () => ok('bootstrap', {
      state: docs.state,
      caps: { resize: true, hotkey: true, tray: true, dialogs: true,
              minW: 340, minH: 460, maxW: 620, maxH: 920,
              compactH: 48, compactHXlarge: 72 },
      dataDir: 'C:/tmp/BlueTodo',
      hotkey: 'Ctrl+Alt+L',
      topmost: true,
      compact: false,
      source: 'primary',
      repairs: 0,
      needsWriteBack: false,
      version: '2.0.0',
    }),
    store_save: (args) => {
      // Mirror the host: reject a payload that is not document-shaped.
      const state = args.payload && args.payload.state;
      const shaped = state && typeof state === 'object'
        && ['v','tasks','filter','locked','tags','theme'].some((k) => k in state);
      if (!shaped) return fail(args.id, 'E_SCHEMA_INVALID', 'not a document', false);
      docs.state = { ...state };
      return ok(args.id, { bytes: JSON.stringify(state).length, rev: args.payload.rev, backupRotated: false });
    },
    store_tick: () => ok('tick', { state: docs.state, goalsRolled: 0, archived: [] }),
    state_status: () => ok('status', { rev: 1, dirty: false, lastSaveError: null, dataDir: 'C:/tmp/BlueTodo' }),
    window_set_geometry: (args) => ok(args.id, { width: 380, height: 680, topmost: true }),
    window_set_compact: (args) => ok(args.id, {}),
    window_set_topmost: (args) => ok(args.id, {}),
    window_begin_resize: (args) => { calls.push(['resize', args.payload.dir]); return ok(args.id, {}); },
    window_begin_drag: (args) => { calls.push(['drag']); return ok(args.id, {}); },
    window_toggle_lock: () => { docs.state.locked = !docs.state.locked; return ok('lck', { locked: docs.state.locked }); },
    window_minimize: (args) => ok(args.id, {}),
    media_delete: (args) => ok(args.id, {}),
    app_quit: (args) => { calls.push(['quit']); return ok(args.id, {}); },
    app_open_data_dir: (args) => ok(args.id, {}),
  };

  window.__TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        calls.push([cmd, args]);
        const handler = handlers[cmd];
        if (!handler) return fail(args && args.id, 'E_UNKNOWN_CMD', cmd, false);
        // Round-trip through JSON so the test sees the same shape the real IPC
        // layer produces (no shared object identity, no undefined values).
        return JSON.parse(JSON.stringify(handler(args || {})));
      },
    },
    event: {
      listen: async (name, handler) => {
        listeners.set(name, handler);
        return () => listeners.delete(name);
      },
    },
  };
  window.__EMIT__ = (event, data) => {
    for (const handler of listeners.values()) handler({ payload: { event, data } });
  };
})();
`;

/** Test bookkeeping. */
const results = [];
let failed = 0;

function check(name, condition, detail = '') {
  const ok = Boolean(condition);
  results.push({ name, ok, detail });
  if (!ok) failed += 1;
  const mark = ok ? 'PASS' : 'FAIL';
  process.stdout.write(`[${mark}] ${name}${ok || !detail ? '' : ` — ${detail}`}\n`);
}

async function main() {
  const { server, port } = await serve();
  // `CHROME_PATH` pins a specific browser build. CI leaves it unset and lets
  // Playwright pick its own; a developer machine often has several revisions
  // installed and the bundled one may not be the one that was downloaded.
  const launchOptions = process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {};
  const browser = await chromium.launch(launchOptions);
  const page = await browser.newPage();

  /** Console errors are failures: a silent exception is the bug class we want out. */
  const consoleErrors = [];
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text());
  });
  page.on('pageerror', (error) => consoleErrors.push(`pageerror: ${error.message}`));

  // The mock must exist before any module runs, hence addInitScript.
  await page.addInitScript(HOST_MOCK);
  await page.goto(`http://127.0.0.1:${port}/index.html?test=1`, { waitUntil: 'networkidle' });
  await page.waitForSelector('#list', { timeout: 5000 });
  await page.waitForTimeout(200);

  // --- boot -------------------------------------------------------------
  check('bootstraps without a console error', consoleErrors.length === 0, consoleErrors.join(' | '));
  check('subtitle shows a date', /^\d{4}-\d{2}-\d{2}/.test(await page.textContent('#subtitle')));
  check('static i18n applied', (await page.textContent('h1')) === '待办清单');
  check('filter chips rendered', (await page.locator('#filters [data-filter]').count()) >= 3);
  check('lock state unlocked', !(await page.getAttribute('#app', 'class')).includes('locked'));

  // --- add a task -------------------------------------------------------
  await page.fill('#newTask', '重构冒烟验证');
  await page.press('#newTask', 'Enter');
  await page.waitForTimeout(120);
  check('task appears', (await page.locator('#list .task').count()) === 1);
  check('task title is exact', (await page.textContent('#list .task .t')) === '重构冒烟验证');
  check('add box cleared', (await page.inputValue('#newTask')) === '');
  check('progress updated', (await page.textContent('#pnum')) === '0 / 1');

  // --- toggle -----------------------------------------------------------
  await page.click('#list .task .check');
  await page.waitForTimeout(120);
  check('task marked done', (await page.getAttribute('#list .task', 'class')).includes('done'));
  check('progress reflects done', (await page.textContent('#pnum')) === '1 / 1');
  await page.click('#list .task .check');
  await page.waitForTimeout(120);
  check('task marked undone', !(await page.getAttribute('#list .task', 'class')).includes('done'));

  // --- persistence ------------------------------------------------------
  // Saving is debounced by 220ms inside the store, so wait past that window
  // before asserting. Asserting earlier would test the timer, not the save.
  await page.waitForFunction(
    () => (window.__HOST_CALLS__ || []).some(([cmd]) => cmd === 'store_save'),
    undefined,
    { timeout: 4000 },
  ).catch(() => {});
  const savedCalls = await page.evaluate(() => {
    const calls = window.__HOST_CALLS__ || [];
    return calls.filter(([cmd]) => cmd === 'store_save').length;
  });
  if (process.env.DEBUG_CALLS) {
    const diag = await page.evaluate(() => ({
      calls: (window.__HOST_CALLS__ || []).map((c) => c[0]),
      dirty: window.__STORE_FOR_TEST__.isDirty(),
      rev: window.__STORE_FOR_TEST__.currentRevision(),
      err: window.__STORE_FOR_TEST__.lastSaveError(),
      tasks: window.__STORE_FOR_TEST__.get().tasks.length,
    }));
    process.stdout.write(`diag: ${JSON.stringify(diag)}\n`);
  }
  check('save was sent to the host', savedCalls >= 1, `calls=${savedCalls}`);

  const savedDoc = await page.evaluate(() => {
    const call = window.__HOST_CALLS__.filter(([cmd]) => cmd === 'store_save').pop();
    return call ? call[1].payload.state : null;
  });
  check('saved document carries the task', Boolean(savedDoc && savedDoc.tasks && savedDoc.tasks.length === 1));
  check('saved document has schema version', Boolean(savedDoc && savedDoc.v === 2));

  // --- editor -----------------------------------------------------------
  await page.click('#list .task [data-act="edit"]');
  await page.waitForTimeout(120);
  check('editor opened', (await page.locator('#editTitle').count()) === 1);
  await page.fill('#editTitle', '改过的标题');
  await page.click('.editor-actions .btn.primary');
  await page.waitForTimeout(150);
  check('editor saved the new title', (await page.textContent('#list .task .t')) === '改过的标题');

  // --- filters ----------------------------------------------------------
  await page.click('#filters [data-filter="done"]');
  await page.waitForTimeout(120);
  check('done filter empties the list', (await page.locator('#list .task').count()) === 0);
  check('empty state shown', (await page.locator('#list .empty').count()) === 1);
  await page.click('#filters [data-filter="all"]');
  await page.waitForTimeout(120);
  check('all filter restores the task', (await page.locator('#list .task').count()) === 1);

  // --- attribute injection (the P0) ------------------------------------
  // A hostile id must land as a literal attribute value, not as new attributes.
  await page.evaluate(() => {
    const store = window.__STORE_FOR_TEST__;
    const doc = store.get();
    doc.tasks[0].id = 'x" onmouseover="window.__PWNED__=1';
    doc.tasks[0].title = '<img src=x onerror="window.__PWNED__=1">';
    doc.tasks[0].images = [{ id: 'i1', file: '../../etc/passwd', name: 'evil', w: 0, h: 0 }];
    store.mutate(() => {}, 'test');
  });
  await page.waitForTimeout(200);
  const pwned = await page.evaluate(() => window.__PWNED__ === 1);
  check('attribute injection did not execute', pwned === false);
  check('no extra element was created', (await page.locator('#list img[src="x"]').count()) === 0);
  const attrProbe = await page.evaluate(() => {
    const node = document.querySelector('#list [data-id]');
    if (!node) return null;
    return {
      id: node.getAttribute('data-id'),
      // The real question: does the element carry an `onmouseover` attribute
      // that the payload tried to introduce?
      injected: node.hasAttribute('onmouseover'),
      attrCount: node.attributes.length,
    };
  });
  check('hostile id present as one attribute', attrProbe !== null && attrProbe.id !== null);
  check('no injected event attribute', attrProbe !== null && attrProbe.injected === false,
    attrProbe ? JSON.stringify(attrProbe) : 'no element');

  // --- settings ---------------------------------------------------------
  await page.click('#settingsBtn');
  await page.waitForTimeout(150);
  check('settings opened', (await page.getAttribute('#settings', 'aria-hidden')) === 'false');
  const settingCount = await page.locator('#settingsBody .setting-row').count();
  check('settings rows rendered', settingCount >= 5, `rows=${settingCount}`);
  await page.selectOption('[data-setting="theme"]', 'midnight');
  await page.waitForTimeout(150);
  check('theme applied to body', (await page.getAttribute('body', 'data-theme')) === 'midnight');
  await page.click('#settingsClose');
  await page.waitForTimeout(120);
  check('settings closed', (await page.getAttribute('#settings', 'aria-hidden')) === 'true');

  // --- history ----------------------------------------------------------
  await page.click('#historyBtn');
  await page.waitForTimeout(200);
  check('history opened', (await page.getAttribute('#history', 'aria-hidden')) === 'false');
  check('calendar grid rendered', (await page.locator('.hist-grid .hist-cell').count()) >= 28);
  await page.click('#histTabs [data-htab="summary"]');
  await page.waitForTimeout(150);
  check('summary tab rendered', (await page.locator('.hist-summary').count()) === 1);
  await page.click('#histClose');
  await page.waitForTimeout(120);

  // --- resize / drag go through the host, not P/Invoke -----------------
  await page.dispatchEvent('.edge-e', 'mousedown');
  await page.waitForTimeout(120);
  const resizeCalls = await page.evaluate(
    () => window.__HOST_CALLS__.filter(([cmd]) => cmd === 'window_begin_resize').length,
  );
  check('edge grip asks the host to resize', resizeCalls >= 1, `calls=${resizeCalls}`);

  // --- archive + undo ---------------------------------------------------
  // The run already holds one live task from the earlier add/edit round, so
  // "clear done" must retire exactly the tasks that are done — not everything.
  const countTasks = () =>
    page.evaluate(() => {
      const tasks = window.__STORE_FOR_TEST__.get().tasks;
      return {
        live: tasks.filter((task) => !task.archived).length,
        archived: tasks.filter((task) => task.archived).length,
        done: tasks.filter((task) => !task.archived && task.done).length,
      };
    });
  const beforeArchive = await countTasks();
  await page.fill('#newTask', '准备归档');
  await page.press('#newTask', 'Enter');
  await page.waitForTimeout(120);
  await page.click('#list .task .check');
  await page.waitForTimeout(120);
  const beforeClear = await countTasks();
  await page.click('#clearDone');
  await page.waitForTimeout(200);
  const afterArchive = await countTasks();
  check(
    'archive removes the finished task from the live list',
    afterArchive.live === beforeClear.live - beforeClear.done &&
      afterArchive.archived === beforeArchive.archived + beforeClear.done,
    `live=${beforeClear.live}->${afterArchive.live} archived=${beforeArchive.archived}->${afterArchive.archived}`,
  );
  check('undo action offered', (await page.locator('#toast .toast-act').count()) === 1);
  await page.click('#toast .toast-act');
  await page.waitForTimeout(200);
  const afterUndo = await countTasks();
  check(
    'undo restores the archived task',
    afterUndo.live === beforeClear.live && afterUndo.archived === beforeArchive.archived,
    `live=${afterUndo.live} archived=${afterUndo.archived}`,
  );

  // --- compact bar ------------------------------------------------------
  await page.click('#compactBtn');
  await page.waitForTimeout(200);
  check('compact mode hides the todo pane', await page.locator('#todoPane').isHidden());
  const compactCall = await page.evaluate(
    () => window.__HOST_CALLS__.filter(([cmd]) => cmd === 'window_set_compact').length,
  );
  check('compact mode told the host', compactCall >= 1);
  await page.click('#cbExpand');
  await page.waitForTimeout(200);
  check('expanding restores the todo pane', await page.locator('#todoPane').isVisible());

  // --- lock -------------------------------------------------------------
  await page.click('#lockBtn');
  await page.waitForTimeout(200);
  check('lock toggled through the host', (await page.getAttribute('#app', 'class')).includes('locked'));
  check('actions hidden while locked', (await page.locator('#list .task .actions').count()) === 0);

  // --- final console sweep ---------------------------------------------
  check('no console errors during the run', consoleErrors.length === 0, consoleErrors.slice(0, 3).join(' | '));

  await browser.close();
  server.close();

  process.stdout.write(`\n${results.length - failed}/${results.length} checks passed\n`);
  if (failed > 0) process.exitCode = 1;
}

await main();
