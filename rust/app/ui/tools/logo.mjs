// Draws every picture of the logo from rust/app/ui/icons/AppIcon.svg: the icon of the exe, the
// pictures of the installer, the icons of the extension, the logo with its background and the
// inline SVGs of the extension. Needs Edge (or EDGE, the path of another Chromium).
//
//   node rust/app/ui/tools/logo.mjs

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const app = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const repo = resolve(app, "..", "..");
const extension = join(repo, "browser-extension");
const logo = readFileSync(join(app, "ui", "icons", "AppIcon.svg"), "utf8").replace(/\r\n/g, "\n").trim();
const inner = logo.replace(/^<svg[^>]*>\n?|\n?<\/svg>$/g, "");

const gradient = (id, x2, y2) =>
  `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="${x2}" y2="${y2}">` +
  `<stop offset="0" stop-color="#0E2A52"/><stop offset="1" stop-color="#030407"/></linearGradient>`;
/** The logo on a black glass tile of 48, lit from above with a bright rim. */
const tile = (x, y, size) =>
  `<g transform="translate(${x} ${y}) scale(${size / 48})"><defs>` +
  `<linearGradient id="tile" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1B3A66"/><stop offset=".5" stop-color="#0A1526"/><stop offset="1" stop-color="#04060B"/></linearGradient>` +
  `<linearGradient id="rim" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".55"/><stop offset="1" stop-color="#fff" stop-opacity=".08"/></linearGradient></defs>` +
  `<rect width="48" height="48" rx="11.5" fill="url(#tile)"/><rect x=".6" y=".6" width="46.8" height="46.8" rx="10.9" fill="none" stroke="url(#rim)" stroke-width="1.2"/>` +
  `<g transform="translate(8.4 8.2) scale(.65)">${inner}</g></g>`;
const picture = (w, h, content) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${content}</svg>`;
const sidebar = picture(164, 314,
  `<defs>${gradient("s", 164, 314)}</defs><rect width="164" height="314" fill="url(#s)"/>${tile(42, 46, 80)}`);
const header = picture(150, 57,
  `<defs>${gradient("h", 70, 57)}</defs><rect width="150" height="57" fill="#fff"/>` +
  `<path d="M0 0H74L56 57H0Z" fill="url(#h)"/>${tile(8, 8, 41)}`);

const iconSizes = [256, 128, 64, 48, 40, 32, 24, 20, 16];
const jobs = [
  // The small ones are the letter alone: a tile leaves it too few pixels.
  ...iconSizes.map((size) => ({ svg: size < 32 ? logo : picture(size, size, tile(0, 0, size)), w: size, h: size, margin: 0 })),
  // The Chrome Web Store wants 16 empty pixels around the 128 one.
  ...[48, 96, 128].map((size) => ({ svg: logo, w: size, h: size, margin: size === 128 ? 16 : 0 })),
  { svg: sidebar, w: 164, h: 314, margin: 0 },
  { svg: header, w: 150, h: 57, margin: 0 },
];

/** Runs in the page: each job as PNG and as RGBA bytes, in base64. */
async function draw(list) {
  const base64 = (bytes) => btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(""));
  const out = [];
  for (const { svg, w, h, margin } of list) {
    const image = new Image();
    image.src = "data:image/svg+xml," + encodeURIComponent(svg);
    await image.decode();
    const canvas = Object.assign(document.createElement("canvas"), { width: w, height: h });
    const context = canvas.getContext("2d");
    context.drawImage(image, margin, margin, w - 2 * margin, h - 2 * margin);
    out.push({
      png: canvas.toDataURL("image/png").split(",")[1],
      rgba: base64(context.getImageData(0, 0, w, h).data),
    });
  }
  document.body.textContent = JSON.stringify(out);
}

const work = mkdtempSync(join(tmpdir(), "atlas-logo-"));
let drawn;
try {
  const page = join(work, "page.html");
  const list = JSON.stringify(jobs).replace(/</g, "\\u003c");
  writeFileSync(page, `<!doctype html><meta charset="utf-8"><body><script>(${draw})(${list})</script>`);
  const edge = process.env.EDGE ?? "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
  const dom = execFileSync(edge, [
    "--headless=new", "--no-first-run", "--virtual-time-budget=10000",
    `--user-data-dir=${join(work, "profile")}`, "--dump-dom", pathToFileURL(page).href,
  ], { encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] });
  drawn = JSON.parse(/<body>(\[.*\])/s.exec(dom)[1]).map((d) => ({
    png: Buffer.from(d.png, "base64"),
    rgba: Buffer.from(d.rgba, "base64"),
  }));
} finally {
  try {
    rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  } catch {
    console.error(`left behind: ${work}`);
  }
}

/** The bitmap of an icon: 32 bits a pixel from the bottom up, and an empty mask. */
function iconBitmap({ rgba }, size) {
  const head = Buffer.alloc(40);
  head.writeUInt32LE(40, 0);
  head.writeInt32LE(size, 4);
  head.writeInt32LE(size * 2, 8);
  head.writeUInt16LE(1, 12);
  head.writeUInt16LE(32, 14);
  const pixels = Buffer.alloc(size * size * 4);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const from = (y * size + x) * 4;
      const to = ((size - 1 - y) * size + x) * 4;
      [pixels[to], pixels[to + 1], pixels[to + 2], pixels[to + 3]] =
        [rgba[from + 2], rgba[from + 1], rgba[from], rgba[from + 3]];
    }
  }
  return Buffer.concat([head, pixels, Buffer.alloc(Math.ceil(size / 32) * 4 * size)]);
}

const images = iconSizes.map((size, i) => (size === 256 ? drawn[i].png : iconBitmap(drawn[i], size)));
const directory = Buffer.alloc(6 + 16 * images.length);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(images.length, 4);
let at = directory.length;
images.forEach((image, i) => {
  const entry = 6 + 16 * i;
  directory[entry] = directory[entry + 1] = iconSizes[i] % 256;
  directory.writeUInt16LE(1, entry + 4);
  directory.writeUInt16LE(32, entry + 6);
  directory.writeUInt32LE(image.length, entry + 8);
  directory.writeUInt32LE(at, entry + 12);
  at += image.length;
});
writeFileSync(join(app, "windows", "icon.ico"), Buffer.concat([directory, ...images]));

const rest = drawn.slice(iconSizes.length);
[48, 96, 128].forEach((size, i) =>
  writeFileSync(join(extension, "public", "icons", `icon-${size}.png`), rest[i].png));

/** A bitmap of 24 bits a pixel, which NSIS wants. */
function bitmap({ rgba }, w, h) {
  const row = Math.ceil((w * 3) / 4) * 4;
  const out = Buffer.alloc(54 + row * h);
  out.write("BM");
  out.writeUInt32LE(out.length, 2);
  out.writeUInt32LE(54, 10);
  out.writeUInt32LE(40, 14);
  out.writeInt32LE(w, 18);
  out.writeInt32LE(h, 22);
  out.writeUInt16LE(1, 26);
  out.writeUInt16LE(24, 28);
  out.writeUInt32LE(row * h, 34);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const from = (y * w + x) * 4;
      const to = 54 + (h - 1 - y) * row + x * 3;
      [out[to], out[to + 1], out[to + 2]] = [rgba[from + 2], rgba[from + 1], rgba[from]];
    }
  }
  return out;
}
writeFileSync(join(app, "package", "installer", "sidebar.bmp"), bitmap(rest[3], 164, 314));
writeFileSync(join(app, "package", "installer", "header.bmp"), bitmap(rest[4], 150, 57));
writeFileSync(join(repo, "assets", "logo", "app_logo_with_background.svg"),
  `<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 48 48">${tile(0, 0, 48)}</svg>\n`);
writeFileSync(join(extension, "src", "components", "AppLogo.ts"),
  `// Written by rust/app/ui/tools/logo.mjs from rust/app/ui/icons/AppIcon.svg.\n` +
  `export const APP_LOGO = ${JSON.stringify(logo.replace(/width="48" height="48"/, 'width="100%" height="100%"').replace(/\n\s*/g, ""))}\n`);
console.log("done");
