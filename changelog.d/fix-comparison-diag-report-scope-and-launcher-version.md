### Fixed

- **Combined comparison failures now emit one warning and omit the `Exit code 1` gate line.** When `--changed-since` fails to resolve a ref or runs outside a Git repository, Fallow prints one warning on stderr and suppresses the `Exit code 1` gate summary because the run exits with code 2.
- **`fallow report --changed-files` now scopes health refactoring targets.** Saved health and combined reports filter `refactoring_targets` and `targets` to the changed file set while keeping the original exit verdict and qualifying clone groups.
- **The npm launcher now prints the binary verification status line when root flags precede `-v`, `-V`, or `--version`.** Leading root options such as `--quiet` or `--root <dir>` no longer suppress the `verified:` status line.
