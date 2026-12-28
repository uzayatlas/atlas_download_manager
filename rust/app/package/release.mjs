// A release from this computer: tests, builds the files in rust/app/target/dist and publishes them.
//
//   node rust/app/package/release.mjs             a rehearsal: everything but the publishing
//   node rust/app/package/release.mjs --publish   pushes main and the tag, makes the release
//
// Before: the version in rust/app/Cargo.toml, a "## <version>" part in CHANGELOG.md, both committed.
// Needs NSIS (MAKENSIS, see package.mjs), Node.js and, to publish, the GitHub CLI signed in (`gh auth login`).
// GitHub runs the tests again on main (.github/workflows/test.yml).

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const dist = join(repo, "rust", "app", "target", "dist");
const logs = join(repo, "rust", "app", "target", "release-logs");
const github = "uzayatlas/atlas_download_manager";
const remote = `https://github.com/${github}.git`;
// A shell that was open before the installation does not have it in its PATH.
const installedGh = "C:\\Program Files\\GitHub CLI\\gh.exe";
const gh = existsSync(installedGh) ? installedGh : "gh";
const publish = process.argv.includes("--publish");
const started = Date.now();
const seconds = () => `${Math.round((Date.now() - started) / 1000)} s`;
const read = (program, ...args) => execFileSync(program, args, { cwd: repo, encoding: "utf8" }).trim();
const stop = (why) => {
  console.error(`no release: ${why}`);
  process.exit(1);
};

const version = /^version = "([^"]+)"/m.exec(readFileSync(join(repo, "rust/app/Cargo.toml"), "utf8"))[1];
const tag = `v${version}`;
const files = [".exe", ".exe.sha256", ".zip", ".zip.sha256"]
  .map((end) => `AtlasDownloadManager_${version}_windows_x64${end}`)
  .concat("AtlasExtension_chrome.zip", "AtlasExtension_firefox.zip");
const notes = readFileSync(join(repo, "CHANGELOG.md"), "utf8")
  .replaceAll("\r\n", "\n")
  .split(/^(?=## )/m)
  .find((part) => part.startsWith(`## ${version}\n`))
  ?.replace(/^.*\n/, "")
  .trim();
if (!notes) stop(`CHANGELOG.md has no "## ${version}"`);
for (const page of ["README.md", "README.tr.md"]) {
  if (!readFileSync(join(repo, page), "utf8").includes(`/${tag}/${files[0]}`)) stop(`the EXE link of ${page} is not ${version}`);
}
if (publish) {
  if (read("git", "status", "--porcelain")) stop("there are changes that are not committed");
  if (read("git", "ls-remote", remote, `refs/tags/${tag}`)) stop(`${tag} is on GitHub already`);
  try {
    execFileSync(gh, ["auth", "status"], { stdio: "ignore" });
  } catch {
    stop("the GitHub CLI is missing or not signed in (gh auth login)");
  }
}
const commit = read("git", "rev-parse", "HEAD");

/** Runs a step with its output in a file; they run side by side. */
mkdirSync(logs, { recursive: true });
const step = (name, command, args, cwd = repo) =>
  new Promise((done, failed) => {
    const child = spawn(command, args, { cwd, env: { ...process.env, ATLAS_POWER_DRY_RUN: "1" } });
    const out = [];
    child.stdout.on("data", (d) => out.push(d));
    child.stderr.on("data", (d) => out.push(d));
    child.on("error", failed);
    child.on("close", (code) => {
      const text = Buffer.concat(out).toString();
      const log = join(logs, `${name}.txt`);
      writeFileSync(log, text);
      if (code === 0) {
        console.log(`${name}: ok (${seconds()})`);
        done();
      } else {
        failed(new Error(`${name} failed, see ${log}\n${text.split("\n").slice(-25).join("\n")}`));
      }
    });
  });
const test = (crate) => ["test", "--release", "--locked", "--manifest-path", join(repo, "rust", crate, "Cargo.toml")];
try {
  await Promise.all([
    step("engine tests", "cargo", test("engine")),
    step("app tests", "cargo", test("app")),
    step("package", process.execPath, [join(repo, "rust/app/package/package.mjs")]),
    step("extension", process.env.ComSpec ?? "cmd.exe", ["/d", "/c", "npm ci && npm run build"], join(repo, "browser-extension")),
  ]);
} catch (e) {
  stop(e.message);
}
const tar = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
for (const browser of ["chrome", "firefox"]) {
  const from = join(repo, "browser-extension", "dist", browser);
  execFileSync(tar, ["-a", "-cf", join(dist, `AtlasExtension_${browser}.zip`), "-C", from, ...readdirSync(from)]);
}
const made = readdirSync(dist);
const missing = files.filter((f) => !made.includes(f));
if (missing.length) stop(`missing: ${missing.join(", ")}`);
console.log(`${files.length} files in ${dist} (${seconds()})`);

if (!publish) {
  console.log("a rehearsal: nothing was published (--publish does it)");
} else {
  // The files must be of the commit that gets the tag.
  if (read("git", "status", "--porcelain") || read("git", "rev-parse", "HEAD") !== commit) stop("the source changed during the build");
  const show = { cwd: repo, stdio: "inherit" };
  execFileSync("git", ["push", remote, `${commit}:refs/heads/main`, `${commit}:refs/tags/${tag}`], show);
  const notesFile = join(logs, "notes.md");
  writeFileSync(notesFile, notes);
  execFileSync(gh, ["release", "create", tag, ...files.map((f) => join(dist, f)), "--repo", github, "--verify-tag",
    "--title", `Atlas Download Manager ${version}`, "--notes-file", notesFile], show);
  console.log(`published ${tag} (${seconds()})`);
}
