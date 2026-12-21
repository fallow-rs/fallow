### Fixed

- **Coverage subcommands no longer panic on a closed stdout pipe.** The coverage setup and upload commands now write stdout through the sink. They exit cleanly on `EPIPE`.
- **Cloud runtime analysis no longer reports `cold-code-detected` for unavailable-only captures.** `fallow coverage analyze --cloud` now returns `unknown` when findings contain only `coverage_unavailable` rows.
- **Cloud runtime context parsing now accepts forward-compatible enum values.** Unknown values for `tracking_state`, `period_tracking_state`, `capturePolicy`, and `risk_band` deserialize conservatively. Malformed responses now name the failing field.
- **Positive-only cloud captures now compute quality ratios from displayed counts.** `fallow coverage analyze --cloud` derives fallback ratios from post-policy counts. It also suppresses `lazy_parse_warning` for positive-only captures.
- **Cloud runtime analysis now rejects local-only detection flags and respects `--quiet`.** `fallow coverage analyze --cloud` exits with code 2 when `--min-observation-volume` or `--low-traffic-threshold` is set. It prints CLI format names on unsupported formats and omits timing lines under `--quiet`.
- **Cloud HTTP errors now classify generic 400 and 403 statuses.** Generic 400 responses exit with code 2, and generic 403 responses exit with code 3. HTTP 429 errors include the `Retry-After` delay when present.
- **Source map upload now explains the git SHA rule on invalid `--git-sha` input.** `fallow coverage upload-source-maps` states that `--git-sha` must contain 7 to 40 hex digits.
