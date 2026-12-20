### Added

- **Security reports support CodeClimate.** Use `fallow security --format codeclimate` or render a saved security report with `fallow report --from`.

### Fixed

- **Saved reports use the same rule IDs as live reports.** SARIF and
  CodeClimate use the rule of each finding. An unknown rule stops the
  render with exit code 2. `fallow duplication` reports invalid range
  markers as `invalid-suppression-marker` findings at `warn` by default.
  This includes files below the minimum clone size.
  Use `--only-rules` or `--skip-rules` to select duplication rules.
  (Closes [#6748](https://github.com/fallow-rs/fallow/issues/6748))
