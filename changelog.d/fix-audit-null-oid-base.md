### Fixed

- **`fallow audit` handles all-zero Git null OIDs in `FALLOW_AUDIT_BASE` and `--base`.**
  CI push events on a newly created branch pass an all-zero Git null OID (40 zeros
  for SHA-1 or 64 zeros for SHA-256, such as GitHub Actions `github.event.before`).
  `FALLOW_AUDIT_BASE` now treats a null OID as unset, emits an `env-value-ignored`
  run notice, and falls back to base auto-detection; explicit `--base <null-oid>`
  exits 2 before `git diff` with an error naming the CI null-OID case and
  suggesting omitting `--base` or using `FALLOW_AUDIT_BASE`.
  (Closes [#5765](https://github.com/fallow-rs/fallow/issues/5765))
