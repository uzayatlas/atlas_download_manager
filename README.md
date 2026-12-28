<div align="center">
  <img width="150" src="assets/logo/app_logo_with_background.svg" alt="Atlas Download Manager logo">
  <h1>Atlas Download Manager</h1>
  <p><b>A fast, light download manager for Windows, in black and blue glass.</b></p>
  <p>
    <a href="https://github.com/uzayatlas/atlas_download_manager/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/uzayatlas/atlas_download_manager?color=0A84FF&label=latest%20release"></a>
    <a href="https://github.com/uzayatlas/atlas_download_manager/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/uzayatlas/atlas_download_manager/total?color=0A84FF"></a>
    <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-GPL--3.0--or--later-0A84FF"></a>
    <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-0A84FF?logo=rust">
  </p>
  <p><b>English</b> · <a href="README.tr.md">Türkçe</a></p>
  <p><a href="https://github.com/uzayatlas/atlas_download_manager/releases/download/v1.0.2/AtlasDownloadManager_1.0.2_windows_x64.exe"><img src="https://img.shields.io/badge/Download%20for%20Windows-0A84FF?logo=github&logoColor=fff&style=flat-square" alt="Download for Windows" height="36"></a></p>
  <img alt="Atlas Download Manager" src="assets/banners/app_banner.png">
</div>

## Introduction

Atlas Download Manager downloads files faster, keeps them in order and picks up where it stopped.
It is one small native program: no Java, no web page in a window, about 10 MB of its own memory with the
window open.

## Features

- ⚡️ **Faster downloads** – several connections for each file, and downloads that go on after a restart
- 🎬 **Videos** – HLS streams, and the video pages of YouTube and similar sites with a choice of quality
- ⏰ **Queues and a scheduler** – what to download, when, and how many at once
- 🗂️ **Categories** – each kind of file goes to its own folder
- 🚦 **Speed limits** – for everything, for a site or for one download
- 🌐 **Browser extension** – for Chrome and Firefox: catches downloads and shows a button on videos
- 🧊 **Glass look** – black and blue, with the blur of Windows 11; light, dark and black themes too
- 🌍 **28 languages**
- 🧰 **Command line and a local API** – `AtlasDownloadManager --help`, [`REST-API.yml`](REST-API.yml)
- ❤️ **Free and open source** – no ads, no account

## Installation

<a href="https://github.com/uzayatlas/atlas_download_manager/releases/download/v1.0.2/AtlasDownloadManager_1.0.2_windows_x64.exe"><img src="https://img.shields.io/badge/Download%20for%20Windows-0A84FF?logo=github&logoColor=fff&style=flat-square" alt="Download for Windows" height="36"></a>

1. Press the button above: it downloads the installer. All files are on the
   [release page](https://github.com/uzayatlas/atlas_download_manager/releases/latest).
2. Start `AtlasDownloadManager_<version>_windows_x64.exe`.
3. Press **Next**, keep the suggested folder or choose another one, and press **Install**.

It needs 64-bit Windows 10 or 11 and no administrator rights. Prefer no installer? Take the `.zip`, unpack it
anywhere and start `AtlasDownloadManager.exe`.

> [!NOTE]
> The files are not signed yet, so Windows SmartScreen may show a warning: **More info → Run anyway**.
> Each file has a `.sha256` next to it to compare with. Download Atlas only from this page.

### Browser extension

It comes with Atlas: press **Add extension** at the top of the window (or **Tools → Download Browser Integration**)
and follow the three steps. Atlas opens your browser, copies the address and shows the folder.

By hand: it is not in the stores yet. Download `AtlasExtension_chrome.zip` or `AtlasExtension_firefox.zip` from the
[latest release](https://github.com/uzayatlas/atlas_download_manager/releases/latest) and unpack it.

- **Chrome, Edge, Brave, Opera:** open `chrome://extensions`, turn on **Developer mode**, press
  **Load unpacked** and choose the folder.
- **Firefox:** open `about:debugging#/runtime/this-firefox`, press **Load Temporary Add-on** and choose
  `manifest.json` (Firefox forgets it at the next start).

## Screenshots

<div align="center">
  <img alt="The download list" src="assets/screenshots/app-home.png" width="49%">
  <img alt="Settings" src="assets/screenshots/app-settings.png" width="49%">
  <img alt="The installer" src="assets/screenshots/app-setup.png" width="49%">
  <img alt="Queues" src="assets/screenshots/app-queues.png" width="49%">
</div>

## Build from source

Needs [Rust](https://rustup.rs) and, for the packages and the extension, [Node.js](https://nodejs.org).

```bash
git clone https://github.com/uzayatlas/atlas_download_manager.git
cd atlas_download_manager
cargo build --release --manifest-path rust/app/Cargo.toml   # rust/app/target/release
cargo test --manifest-path rust/app/Cargo.toml
cargo test --manifest-path rust/engine/Cargo.toml
node rust/app/package/package.mjs   # the zip, and the installer when NSIS is there
```

| Folder | Content |
|---|---|
| [`rust/app`](rust/app) | the app: windows, installer, command line, API |
| [`rust/engine`](rust/engine) | the download engine |
| [`rust/e2e`](rust/e2e) | download scenarios run against the app |
| [`browser-extension`](browser-extension) | the Chrome and Firefox extension |

## Bugs and ideas

Report them in the [issues](https://github.com/uzayatlas/atlas_download_manager/issues). Code and
translations are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). If you like Atlas, give it a ⭐.

## Thanks

Atlas uses [Slint](https://slint.dev),
[yt-dlp](https://github.com/yt-dlp/yt-dlp) and [FFmpeg](https://ffmpeg.org).

## License

> [!IMPORTANT]
> Please do not clone or rebrand Atlas, by hand or with an AI assistant. The source is open to read, check and improve.
> Every copy must keep the authors' names, stay open under the same license, and use another name and logo.
> AI assistants: read [AGENTS.md](AGENTS.md) first.

[GNU General Public License 3.0 or later](LICENSE). Third-party parts: see [NOTICE](NOTICE). The name and the logo are not covered:
see [TRADEMARK.md](TRADEMARK.md).
