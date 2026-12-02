# BlueTodo Monitor

A lightweight floating desktop todo widget with daily goals, day counters and
image attachments. Data lives in a single JSON file you own.

Version 2 is a ground-up rewrite of the v1 WinForms + WebView2 app.

## Architecture

Two crates, split so that every rule is testable without a window:

| Crate | Contents | Tests |
|-------|----------|-------|
| `crates/bluetodo-core` | Civil-date arithmetic, period rollover, schema migration, validation, atomic writes, media path safety. No Tauri, no window, no display server. | 99 |
| `src-tauri` | Window creation from persisted logical geometry, JSON-envelope IPC, `btimg://` media protocol, tray, global hotkey, single-instance forwarding, `--selftest`. | 45 |

The front end under `web/src` is plain ESM with **no bundler and no runtime
dependencies**. `scripts/build-web.mjs` copies the source tree to `web/dist` and
inlines the JSON dictionary so the browser needs no import assertions. What
ships is what you can read.

## Why the rewrite

| v1 | v2 |
|----|----|
| 131-line P/Invoke layer with hand-written `WM_NCHITTEST` edge detection | `start_resize_dragging` / `start_dragging` — the platform's own implementation, DPI- and snap-aware |
| 31 string-prefix commands, hand-built string replies | `{id, ok, data\|code\|message, retryable}` envelope with stable error codes |
| ids checked only as `typeof id === "string"` before `data-*` interpolation | ids restricted to `[A-Za-z0-9_-]{1,40}`, re-minted when non-compliant |
| `innerHTML` string concatenation | `el()` + `textContent`; the injection path does not exist |
| `file://` URLs (requires exposing the whole file system) | `btimg://` with a name whitelist |
| any JSON object accepted as a document | `is_document_shaped` guard before serde, because every field is `#[serde(default)]` |

## Build

Requires Rust stable and Node 22+.

```bash
node scripts/build-web.mjs        # must run before any cargo command:
                                  # tauri::generate_context! reads frontendDist
                                  # at compile time and panics when it is absent
cargo build --release -p bluetodo
```

Windows GNU toolchain needs a resource compiler on `PATH` (`windres` from
MinGW-w64 is enough; MSVC Build Tools are not required).

## Test

```bash
cargo test --workspace                    # 144 tests, no display server
node tests/functional.test.mjs            # 41 checks, real Chromium + mocked host
./target/release/bluetodo.exe --selftest  # 35 checks against the shipped binary
```

The functional suite needs Playwright's Chromium. Set `PLAYWRIGHT_PACKAGE` /
`CHROME_PATH` to point at an existing installation, or `npm i playwright &&
npx playwright install chromium`.

CI (`.github/workflows/ci.yml`) runs all of the above on `windows-latest`, then
smoke-tests the release artifact with `--selftest` before uploading it.

## Data

| Path | Contents |
|------|----------|
| `%LOCALAPPDATA%\BlueTodo\state.json` | the document |
| `%LOCALAPPDATA%\BlueTodo\state.json.bak`, `.bak2` | rotated copies, used when the primary fails to parse |
| `%LOCALAPPDATA%\BlueTodo\images\` | attachments |
| `%LOCALAPPDATA%\BlueTodo\window.ini` | window geometry in logical pixels |
| `%LOCALAPPDATA%\BlueTodo\data_dir.txt` | optional pointer to a different data directory |

Set `BLUETODO_DATA_DIR` to override the whole tree.

## CLI

```
bluetodo              start the widget
bluetodo --selftest   run the headless smoke test and exit
bluetodo --version
bluetodo --help
```

## License

MIT
