// Gets the programs behind the "video page" downloads into rust/app/package/tools (git-ignored),
// from which package.mjs copies them into the release:
//
//   yt-dlp.exe             https://github.com/yt-dlp/yt-dlp (Unlicense; the exe holds GPLv3+ parts)
//   ffmpeg/                the LGPL build that ffmpeg.org links to, without the player
//
//   node rust/app/package/tools.mjs
//
// The versions and their SHA-256 are fixed here: a new version is a change of this file. GitHub
// drops the daily ffmpeg builds after a while; take a new one from the releases page then.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const tools = join(dirname(fileURLToPath(import.meta.url)), "tools");
const YT_DLP = {
  url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe",
  sha256: "4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6",
};
const TEXTS = [
  ["yt-dlp-LICENSE.txt", {
    url: "https://raw.githubusercontent.com/yt-dlp/yt-dlp/2026.12.12/LICENSE",
    sha256: "7e12e5df4bae12cb21581ba157ced20e1986a0508dd10d0e8a4ab9a4cf94e85c",
  }],
  ["yt-dlp-THIRD_PARTY_LICENSES.txt", {
    url: "https://raw.githubusercontent.com/yt-dlp/yt-dlp/2026.12.12/THIRD_PARTY_LICENSES.txt",
    sha256: "510233b06ab5222b087d3384ac82ee3f369fde9991fb71e08175d88b72383584",
  }],
];
const FFMPEG = {
  url: "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-12-22-12-44/ffmpeg-n8.1.4-43-gfc652537fd-win64-lgpl-shared-8.1.zip",
  sha256: "19bcd5be9beb28c6dc9574bf9305c69132b265c23105ad576f5e7e4e95d4883f",
};

async function download(url) {
  const answer = await fetch(url);
  if (!answer.ok) throw new Error(`${answer.status} for ${url}`);
  return Buffer.from(await answer.arrayBuffer());
}

async function get({ url, sha256 }) {
  let bytes;
  // A server that is busy for a moment must not end a release build.
  for (let tries = 1; !bytes; tries++) {
    console.log(`getting ${url}`);
    try {
      bytes = await download(url);
    } catch (e) {
      if (tries === 5) throw e;
      console.log(`${e.message}, again in ${tries * 5} s`);
      await new Promise((done) => setTimeout(done, tries * 5000));
    }
  }
  const found = createHash("sha256").update(bytes).digest("hex");
  if (found !== sha256) throw new Error(`wrong SHA-256 for ${url}: ${found}`);
  return bytes;
}

mkdirSync(tools, { recursive: true });
const isRight = (file, sha256) =>
  existsSync(file) && createHash("sha256").update(readFileSync(file)).digest("hex") === sha256;
for (const [name, source] of [["yt-dlp.exe", YT_DLP], ...TEXTS]) {
  if (!isRight(join(tools, name), source.sha256)) {
    writeFileSync(join(tools, name), await get(source));
  }
}
const ffmpeg = join(tools, "ffmpeg");
const stamp = join(ffmpeg, "source.txt");
if (!existsSync(stamp) || !readFileSync(stamp, "utf8").includes(FFMPEG.sha256)) {
  rmSync(ffmpeg, { recursive: true, force: true });
  const work = join(tools, "work");
  rmSync(work, { recursive: true, force: true });
  mkdirSync(work, { recursive: true });
  const zip = join(work, "ffmpeg.zip");
  writeFileSync(zip, await get(FFMPEG));
  execFileSync(join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe"), ["-xf", zip, "-C", work]);
  const [folder] = readdirSync(work).filter((n) => n !== "ffmpeg.zip");
  mkdirSync(ffmpeg);
  cpSync(join(work, folder, "LICENSE.txt"), join(ffmpeg, "LICENSE.txt"));
  for (const file of readdirSync(join(work, folder, "bin")).filter((n) => n !== "ffplay.exe")) {
    cpSync(join(work, folder, "bin", file), join(ffmpeg, file));
  }
  writeFileSync(stamp, `${FFMPEG.url}\nsha256 ${FFMPEG.sha256}\nsource: https://github.com/FFmpeg-Builds/FFmpeg-Builds, https://git.ffmpeg.org/ffmpeg.git\n`);
  rmSync(work, { recursive: true, force: true });
}
console.log(tools);
