### Fixed

- **Saved reports use the same rule IDs as live reports.** SARIF and
  CodeClimate use the rule of each finding. `fallow security` accepts
  `--format codeclimate`. `fallow duplication` reports invalid range
  markers as `invalid-suppression-marker` findings at `warn` by default.
  Use `--only-rules` or `--skip-rules` to select duplication rules.
  (Closes [#6748](https://github.com/fallow-rs/fallow/issues/6748))
