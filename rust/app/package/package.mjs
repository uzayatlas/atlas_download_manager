// Builds the Windows release files of the Rust app in rust/app/target/dist, named as the Kotlin
// build names them (`CiUtils.getTargetFileName`), which is how the updater finds them:
//
//   AtlasDownloadManager_<version>_windows_x64.zip   the app in an AtlasDownloadManager folder
//   AtlasDownloadManager_<version>_windows_x64.exe   the installer (needs NSIS)
//
// each with a .sha256 file. The version is the one of rust/app/Cargo.toml. Works offline once
// tools.mjs has got yt-dlp and ffmpeg and npm has the packages of the extension in its cache.
//
//   node rust/app/package/package.mjs
//
// The installer script is `installer/nsis-script-template.nsi`, taken from Kotlin. Without NSIS
// (`C:\Program Files (x86)\NSIS`, or MAKENSIS) only the zip is made, and the exit code is 2.

import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const app = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repo = resolve(app, "..", "..");
const name = "AtlasDownloadManager";
const target = "x86_64-pc-windows-msvc";
// Not the everyday target folder: these flags would build every crate there again.
const build = join(app, "target", "package");
const dist = join(app, "target", "dist");
const run = (program, args, options = {}) =>
  execFileSync(program, args, { stdio: "inherit", ...options });

const cargoToml = readFileSync(join(app, "Cargo.toml"), "utf8");
const version = /^version = "([^"]+)"/m.exec(cargoToml)[1];
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  throw new Error(`the updater offers no version such as ${version}`);
}

// The browser extension, built while cargo works.
const extension = join(repo, "browser-extension");
const npm = spawn(process.env.ComSpec ?? "cmd.exe", ["/d", "/c", "npm ci --prefer-offline && npm run build"], {
  cwd: extension,
  stdio: "inherit",
});
const extensionBuilt = new Promise((done, failed) => {
  npm.on("error", failed);
  npm.on("close", (code) => (code === 0 ? done() : failed(new Error(`the extension build ended with ${code}`))));
});

run("cargo", ["build", "--release", "--offline", "--locked", "--target", target, "--target-dir", build], {
  cwd: app,
  env: {
    ...process.env,
    // `native_messaging::PACKAGED`: this build registers itself with the browsers.
    ATLAS_PACKAGED: "1",
    CARGO_ENCODED_RUSTFLAGS: [
      // The C runtime goes in the exe: a computer without the Visual C++ package can start it.
      "-Ctarget-feature=+crt-static",
      // No folder names of this computer in the messages of a panic.
      `--remap-path-prefix=${process.env.CARGO_HOME ?? join(homedir(), ".cargo")}=cargo`,
      `--remap-path-prefix=${repo}=atlas`,
    ].join("\x1f"),
  },
});

rmSync(dist, { recursive: true, force: true });
const folder = join(dist, name);
mkdirSync(folder, { recursive: true });
copyFileSync(join(build, target, "release", `${name.toLowerCase()}.exe`), join(folder, `${name}.exe`));
copyFileSync(join(repo, "LICENSE"), join(folder, "LICENSE.txt"));
copyFileSync(join(repo, "LICENSE-APACHE"), join(folder, "LICENSE-APACHE.txt"));
copyFileSync(join(repo, "NOTICE"), join(folder, "NOTICE.txt"));
// `video::program` of the engine looks here.
run(process.execPath, [join(app, "package", "tools.mjs")]);
cpSync(join(app, "package", "tools"), join(folder, "tools"), { recursive: true });
// The window that adds the extension looks here (`extension.rs`).
await extensionBuilt;
for (const [browser, name] of [["chrome", "Atlas-Chrome"], ["firefox", "Atlas-Firefox"]]) {
  cpSync(join(extension, "dist", browser), join(folder, "extension", name), { recursive: true });
}

const base = `${name}_${version}_windows_x64`;
const written = (file) => {
  const hash = createHash("sha256").update(readFileSync(join(dist, file))).digest("hex");
  writeFileSync(join(dist, `${file}.sha256`), `${hash}  ${file}\n`);
  console.log(join(dist, file));
};

// The tar of Windows writes zip files, and the updater reads them with it.
const tar = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
run(tar, ["-a", "-cf", join(dist, `${base}.zip`), "-C", dist, name]);
written(`${base}.zip`);

const installer = join(app, "package", "installer");
const about = readFileSync(join(app, "src", "about.rs"), "utf8");
const site = /const SOURCE_CODE: &str =\s*"([^"]+)"/.exec(about)[1];
const installed = readdirSync(folder, { recursive: true })
  .map((file) => statSync(join(folder, file)))
  .reduce((sum, file) => sum + (file.isFile() ? file.size : 0), 0);
const values = {
  app_publisher: "Atlas Download Manager",
  app_name: name,
  app_display_name: "Atlas Download Manager",
  // `paths::DATA_DIR_NAME`: what "Remove User Data" deletes.
  app_data_dir_name: /DATA_DIR_NAME: &str = "([^"]+)"/.exec(
    readFileSync(join(app, "src", "paths.rs"), "utf8"),
  )[1],
  app_version: version,
  app_version_with_build: `${version}.0`,
  app_display_version: version,
  source_code_url: site,
  project_website: site,
  copyright: "© 2026-present Atlas Download Manager. GPL-3.0-or-later.",
  input_dir: folder,
  installed_bytes: installed,
  installed_kb: Math.ceil(installed / 1024),
  license_file: join(repo, "LICENSE"),
  // The programs of a Kotlin install in the same folder: stopped and removed.
  native_messaging_host_binary_name: `${name}NativeMessagingHost`,
  cli_binary_name: `${name}Cli`,
  // `native_messaging::HOST`.
  native_messaging_host_name: /const HOST: &str = "([^"]+)"/.exec(
    readFileSync(join(app, "src", "native_messaging.rs"), "utf8"),
  )[1],
  sidebar_image_file: join(installer, "sidebar.bmp"),
  header_image_file: join(installer, "header.bmp"),
  icon_file: join(app, "windows", "icon.ico"),
  output_file: join(dist, `${base}.exe`),
};
const script = readFileSync(join(installer, "nsis-script-template.nsi"), "utf8").replace(
  /\{\{ (\w+) \}\}/g,
  (_, key) => {
    if (!(key in values)) throw new Error(`no value for {{ ${key} }}`);
    return values[key];
  },
);
const scriptFile = join(build, "installer.nsi");
writeFileSync(scriptFile, script);
const makensis = process.env.MAKENSIS ?? "C:\\Program Files (x86)\\NSIS\\makensis.exe";
if (existsSync(makensis)) {
  run(makensis, ["/V2", "/INPUTCHARSET", "UTF8", scriptFile]);
  written(`${base}.exe`);
} else {
  console.error(`no installer: NSIS is not installed (${makensis})`);
  process.exitCode = 2;
}
