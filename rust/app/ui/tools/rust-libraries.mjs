// Writes rust/app/credits/libraries.json: the crates linked into the Windows build of the app
// (normal dependencies, no proc-macros, no crates of this repository), for the open source
// libraries window. Kotlin reads `aboutlibraries.json` of its Gradle build; the Rust app lists
// what it ships. Run from anywhere after a dependency change; works offline.
//
//   node rust/app/ui/tools/rust-libraries.mjs

import { execFileSync } from "node:child_process";
import { writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const app = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const target = "x86_64-pc-windows-msvc";
const run = (args) =>
  execFileSync("cargo", args, { cwd: app, encoding: "utf8", maxBuffer: 64 << 20 });

const linked = new Set(
  run(["tree", "--offline", "-e", "normal,no-proc-macro", "--target", target, "--prefix", "none", "--format", "{p}"])
    .split(/\r?\n/)
    .map((l) => l.replace(" (*)", "").trim())
    .filter(Boolean)
    .map((l) => l.split(" ").slice(0, 2).join(" ")),
);
const meta = JSON.parse(
  run(["metadata", "--offline", "--format-version", "1", "--filter-platform", target]),
);

const libraries = meta.packages
  .filter((p) => p.source && linked.has(`${p.name} v${p.version}`))
  .map((p) => ({
    name: p.name,
    version: p.version,
    description: (p.description ?? "").replace(/\s+/g, " ").trim(),
    authors: (p.authors ?? []).map((a) => a.replace(/\s*<[^>]*>\s*/g, "").trim()).filter(Boolean),
    license: p.license ?? "",
    repository: p.repository ?? "",
    homepage: p.homepage ?? "",
  }))
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

const out = join(app, "credits", "libraries.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, JSON.stringify(libraries, null, 1) + "\n");
console.log(`${libraries.length} crates -> ${out}`);
