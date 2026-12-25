### Changed

- **`unused-file` now defaults to `warn` instead of `error`.** With default settings, Fallow still reports unused files, and a new unused file does not fail a gate. To fail gates on unused files without `--fail-on-findings`, set `"rules": { "unused-file": "error" }` in `.fallowrc.json` (or `unused-file = "error"` under `[rules]` in `fallow.toml`).
