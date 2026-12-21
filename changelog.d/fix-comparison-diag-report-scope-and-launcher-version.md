### Fixed

- **Combined comparison failures now emit one warning and omit the `Exit code 1` gate line.** When `--changed-since` fails or runs outside Git, Fallow prints one warning on stderr. It also suppresses the `Exit code 1` gate summary because the run exits with code 2.
- **`fallow report --changed-files` now scopes health refactoring targets.** Saved health and combined reports filter `refactoring_targets` and `targets`, including grouped entries, to the changed file set. They keep the original exit verdict and qualifying clone groups.
- **The npm launcher now prints the binary verification status line when root flags precede `-v`, `-V`, or `--version`.** Leading root options such as `--quiet` or `--root <dir>` keep the `verified:` status line for human output. JSON version queries omit that plain-text line.
