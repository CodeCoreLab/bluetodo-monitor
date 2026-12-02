#!/usr/bin/env node
// Build the front end into `web/dist`.
//
// No bundler: the app is native ESM and the webview resolves the module graph
// directly. That keeps the dependency tree at zero, which matters because the
// output ships inside the desktop binary — every third-party build tool would
// be one more supply-chain surface for a four-file UI.
//
// What the build does:
//   * copies `.html` / `.css` / `.js` (and images) from `src/` to `dist/`,
//   * inlines the JSON dictionary into i18n.js, because
//     `import ... with { type: 'json' }` is not available in every WebView2
//     build and the failure mode there is a blank window with no message,
//   * refuses to finish if the entry point or app.js is missing.

import { readdir, readFile, writeFile, mkdir, rm, stat } from 'node:fs/promises';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, relative, extname } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const srcDir = join(root, 'web', 'src');
const outDir = join(root, 'web', 'dist');

/** Extensions copied verbatim. `.json` is absent on purpose: it gets inlined. */
const COPYABLE = new Set(['.html', '.css', '.js', '.svg', '.png', '.ico']);

/** Every file under `dir`, recursively. */
async function walk(dir) {
  const out = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...await walk(full));
    else out.push(full);
  }
  return out;
}

/** Parsed JSON cache so the dictionary is read once. */
const jsonCache = new Map();

function readJson(path) {
  if (!jsonCache.has(path)) {
    jsonCache.set(path, JSON.parse(readFileSync(path, 'utf8')));
  }
  return jsonCache.get(path);
}

/**
 * Replace `import x from './y.json' [with {...}]` with an inlined literal.
 *
 * The dictionary is static, so inlining removes both a runtime fetch and a
 * dependency on an import assertion the webview may not implement.
 */
function inlineJsonImports(source, filePath) {
  return source.replace(
    /import\s+(\w+)\s+from\s+['"]([^'"]+\.json)['"]\s*(?:with\s*\{[^}]*\}\s*)?;?/g,
    (whole, binding, spec) => {
      const resolved = join(dirname(filePath), spec);
      if (!existsSync(resolved)) return whole;
      return `const ${binding} = ${JSON.stringify(readJson(resolved))};`;
    },
  );
}

async function build() {
  if (!existsSync(srcDir)) throw new Error(`missing source directory ${srcDir}`);
  if (existsSync(outDir)) await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });

  const files = await walk(srcDir);
  let copied = 0;
  let inlined = 0;

  for (const file of files) {
    const ext = extname(file);
    if (!COPYABLE.has(ext)) continue;
    const dest = join(outDir, relative(srcDir, file));
    await mkdir(dirname(dest), { recursive: true });

    if (ext === '.js') {
      const source = await readFile(file, 'utf8');
      const patched = source.includes('.json') ? inlineJsonImports(source, file) : source;
      if (patched !== source) inlined += 1;
      await writeFile(dest, patched, 'utf8');
    } else {
      await writeFile(dest, await readFile(file));
    }
    copied += 1;
  }

  const entry = join(outDir, 'index.html');
  if (!existsSync(entry)) throw new Error('index.html missing from dist');
  const entrySize = (await stat(entry)).size;
  if (entrySize < 500) throw new Error(`index.html looks truncated (${entrySize} bytes)`);

  if (!existsSync(join(outDir, 'app.js'))) {
    throw new Error('app.js missing from dist; tauri.conf.json serves it as the entry module');
  }

  process.stdout.write(`web/dist: ${copied} files, ${inlined} with an inlined JSON dictionary\n`);
}

await build();
