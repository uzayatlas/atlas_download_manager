#!/bin/sh
# Run by `app record` and `app replay` before each server start (`--db-reset`): writes the
# integration settings the HTTP cases expect into the portable data folder of the Rust release
# build. The key is a test value for these local
# builds only; with it the `headless-key-*` cases reach `IntegrationHandler.addDownload`.
set -e
root="$(cd "$(dirname "$0")/../.." && pwd)"
# The two dialogs off: they open in the middle of the screen for every download started.
settings='{"apiAuthKey":"AtlasReplayKey0123456789","showDownloadProgressDialog":false,"showDownloadCompletionDialog":false}'
dir="$root/rust/app/target/release/.atlasdm/config"
mkdir -p "$dir"
printf '%s' "$settings" > "$dir/appSettings.json"
