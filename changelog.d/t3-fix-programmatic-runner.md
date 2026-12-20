### Breaking

- **`fallow fix --yes` and `--force` require `--plan` even at a terminal.**
  Save a preview with `fallow fix --dry-run --format json > plan.json`.
  After review, use `fallow fix --plan plan.json` or read the approved
  preview from standard input with `fallow fix --plan - < plan.json`.
  At a terminal, `fallow fix` shows the edits and asks for confirmation.
  A failed preview or a negative answer stops all writes and exits 2.
  ([#6407](https://github.com/fallow-rs/fallow/issues/6407))

### Fixed

- Both VS Code fix commands show the proposed changes before confirmation.
  The extension sends the approved JSON preview to `fallow fix --plan -`.
  If a file changes, review a new preview before applying fixes.
  ([#6529](https://github.com/fallow-rs/fallow/issues/6529))
