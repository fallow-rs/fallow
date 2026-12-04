### Fixed

- **`fallow audit` handles the all-zero Git null OID in `FALLOW_AUDIT_BASE` and `--base`.** A CI push event for a new branch passes a null OID (40 zeros for SHA-1, 64 zeros for SHA-256), for example in GitHub Actions `github.event.before`. `FALLOW_AUDIT_BASE` now treats a null OID as unset, so the audit auto-detects the base and emits an `env-value-ignored` run notice. An explicit `--base` wins over the variable and gives no notice. `--base <null-oid>` now exits 2 before `git diff`. The error names the CI case and tells you to omit `--base` or to use `FALLOW_AUDIT_BASE`. Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the fix.
  (Closes [#5765](https://github.com/fallow-rs/fallow/issues/5765))
