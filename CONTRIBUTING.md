# Contributing to Atlas Download Manager

Bug reports, ideas, translations and code are welcome.

## Bug reports

- Check that you use the latest release, and search the
  [issues](https://github.com/uzayatlas/atlas_download_manager/issues) first.
- Say what you did, what happened and what you expected, with the version of the app and of Windows.
- If you find the cause, write it in the issue.

## Translations

The texts are in [`rust/app/locales`](rust/app/locales), one file for each language; `en_US.properties`
is the source. Change or add a file and open a pull request.

## Code

- Open an issue before a larger change, so that the work is not lost.
- Test what you change: `cargo test` in `rust/app` and `rust/engine`. Add a test for a fix.
- You must understand the code you send, whatever tools you wrote it with.
- Your contribution comes under the license of the project, [GPL-3.0-or-later](LICENSE).
