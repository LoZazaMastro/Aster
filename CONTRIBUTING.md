# Contributing to Aster

Thanks for helping. The most useful thing you can send is a bug report with what you
did, the store or emulator involved, your controller, and the log
(`%LOCALAPPDATA%\Aster\Logs\aster.log`). Have a quick look through it first and remove
anything you would rather not share.

## Pull requests

- `npm run dev` runs the interface in a browser with a sample library; most interface
  work needs nothing else. Changes that touch scanning, launching or the stores need a
  Windows machine to test.
- Every screen has to work with a controller alone, and look right in both themes.
- New text goes through `t()` and needs its translations.
- Before opening a PR: `npm run build` and `cargo test --manifest-path src-tauri/Cargo.toml`.

## License of contributions

Aster is licensed under GPL-3.0-or-later. By submitting a contribution you agree that it
is licensed under the same terms.
