// Generate the app icon set from a single vector description.
//
// There is no image dependency in this repo and no designer asset to import, so
// the icon is rasterised here: a rounded blue square with a white check mark.
// Output is written as PNG (for the tray / window icon) and ICO (for the Windows
// resource that tauri-build embeds into the executable).
//
// Run: node scripts/gen-icons.mjs
import { deflateSync } from 'node:zlib';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const outDir = join(here, '..', 'src-tauri', 'icons');

const BG = [37, 99, 235]; // #2563eb
const FG = [255, 255, 255];

/** Signed distance to a rounded rectangle centred in a unit square. */
function roundedRectSdf(x, y, halfW, halfH, radius) {
  const dx = Math.abs(x) - halfW + radius;
  const dy = Math.abs(y) - halfH + radius;
  const ax = Math.max(dx, 0);
  const ay = Math.max(dy, 0);
  return Math.hypot(ax, ay) + Math.min(Math.max(dx, dy), 0) - radius;
}

/** Distance from a point to a thick line segment. */
function segmentDistance(px, py, ax, ay, bx, by) {
  const vx = bx - ax;
  const vy = by - ay;
  const wx = px - ax;
  const wy = py - ay;
  const len2 = vx * vx + vy * vy;
  const t = len2 === 0 ? 0 : Math.min(1, Math.max(0, (wx * vx + wy * vy) / len2));
  return Math.hypot(wx - vx * t, wy - vy * t);
}

/** Render one square RGBA frame at `size` pixels. */
function render(size) {
  const pixels = Buffer.alloc(size * size * 4);
  const aa = 1.5 / size; // one and a half pixels of anti-aliasing, in unit space

  for (let py = 0; py < size; py++) {
    for (let px = 0; px < size; px++) {
      // Map the pixel centre into [-0.5, 0.5] on both axes.
      const x = (px + 0.5) / size - 0.5;
      const y = (py + 0.5) / size - 0.5;

      const body = roundedRectSdf(x, y, 0.44, 0.44, 0.16);
      const bodyAlpha = Math.min(1, Math.max(0, 0.5 - body / aa));

      // Check mark: two segments forming a tick.
      const d1 = segmentDistance(x, y, -0.21, 0.02, -0.05, 0.19);
      const d2 = segmentDistance(x, y, -0.05, 0.19, 0.22, -0.17);
      const stroke = 0.075;
      const checkAlpha = Math.min(1, Math.max(0, 0.5 - (Math.min(d1, d2) - stroke) / aa));

      const alpha = bodyAlpha;
      if (alpha <= 0) continue;

      const mix = checkAlpha;
      const r = Math.round(BG[0] * (1 - mix) + FG[0] * mix);
      const g = Math.round(BG[1] * (1 - mix) + FG[1] * mix);
      const b = Math.round(BG[2] * (1 - mix) + FG[2] * mix);

      const offset = (py * size + px) * 4;
      pixels[offset] = r;
      pixels[offset + 1] = g;
      pixels[offset + 2] = b;
      pixels[offset + 3] = Math.round(alpha * 255);
    }
  }
  return pixels;
}

const CRC_TABLE = (() => {
  const table = new Int32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c;
  }
  return table;
})();

function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([length, body, crc]);
}

/** Encode RGBA pixels as a PNG buffer. */
function encodePng(pixels, size) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // colour type: RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  // One filter byte (0 = none) per scanline.
  const raw = Buffer.alloc(size * (size * 4 + 1));
  for (let y = 0; y < size; y++) {
    const rowStart = y * (size * 4 + 1);
    raw[rowStart] = 0;
    pixels.copy(raw, rowStart + 1, y * size * 4, (y + 1) * size * 4);
  }

  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

/**
 * Build an ICO containing PNG-compressed frames.
 *
 * Vista and later read PNG payloads inside ICO entries directly, which keeps the
 * file small and lets us reuse the exact PNG encoder above.
 */
function encodeIco(frames) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0); // reserved
  header.writeUInt16LE(1, 2); // type: icon
  header.writeUInt16LE(frames.length, 4);

  const entries = [];
  let offset = 6 + frames.length * 16;
  for (const { size, png } of frames) {
    const entry = Buffer.alloc(16);
    entry[0] = size >= 256 ? 0 : size; // width, 0 means 256
    entry[1] = size >= 256 ? 0 : size; // height
    entry[2] = 0; // palette count
    entry[3] = 0; // reserved
    entry.writeUInt16LE(1, 4); // colour planes
    entry.writeUInt16LE(32, 6); // bits per pixel
    entry.writeUInt32BE(0, 8);
    entry.writeUInt32LE(png.length, 8);
    entry.writeUInt32LE(offset, 12);
    entries.push(entry);
    offset += png.length;
  }

  return Buffer.concat([header, ...entries, ...frames.map((f) => f.png)]);
}

mkdirSync(outDir, { recursive: true });

for (const size of [32, 128, 256]) {
  const png = encodePng(render(size), size);
  writeFileSync(join(outDir, `${size}x${size}.png`), png);
}

const icoFrames = [16, 32, 48, 64, 128, 256].map((size) => ({
  size,
  png: encodePng(render(size), size),
}));
writeFileSync(join(outDir, 'icon.ico'), encodeIco(icoFrames));

// A 512px PNG is what the Linux / macOS bundlers want; harmless on Windows.
writeFileSync(join(outDir, 'icon.png'), encodePng(render(512), 512));

console.log(`icons written to ${outDir}`);
