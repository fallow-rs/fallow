### Fixed

- **The GitHub Action rejects more `artifacts-dir` values outside the workspace.** The Action now exits with code 2 for backslashes (such as `..\outside`, `\abs\path`, or `artifacts\nested`), Windows drive-qualified paths (such as `C:\reports` or `C:reports`), and values with ASCII control characters (such as tabs or newlines). Before, the Action accepted these values. ([#8192](https://github.com/fallow-rs/fallow/pull/8192))
