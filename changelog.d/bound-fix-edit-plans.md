### Added

- **`fallow fix --plan <FILE>` applies an approved JSON preview.** Save the
  output of `fallow fix --dry-run --format json`. If the files, findings,
  policy or edits change, Fallow exits with code 2 before it writes any fix.
  The report separates absent findings from findings that a new rule hides.
  Unattended `--yes` without a plan exits with code 2.
  (Closes [#6407](https://github.com/fallow-rs/fallow/issues/6407))
