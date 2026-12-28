# Atlas Download Manager Browser Integration

The Chrome and Firefox extension of [Atlas Download Manager](https://github.com/uzayatlas/atlas_download_manager).
It talks to the app on port 15152 and through the native messaging host `com.atlasdownloadmanager`.

- Adds `Download with Atlas DM` to the context menu
- Captures the download links you click
- Shows a download button on the videos of a page, with a list of qualities; the app gets those of
  YouTube and similar sites with yt-dlp (not in the build for the Chrome Web Store, which refuses it)
- Shows a `Download selected` popup when you select a part of a page that has links

## Build

```bash
npm ci
npm run build          # dist/chrome and dist/firefox, to load in the browsers
npm run pack:chrome    # dist/chrome.zip for the Chrome Web Store, without the development key
npm run pack:firefox   # dist/firefox.zip for addons.mozilla.org
```

- Chrome: `chrome://extensions`, developer mode, "Load unpacked", `dist/chrome`.
- Firefox: `about:debugging#/runtime/this-firefox`, "Load Temporary Add-on",
  `dist/firefox/manifest.json` (gone after a restart; a permanent install needs a signature of
  Mozilla). Grant "Native Messaging" on the options page.
