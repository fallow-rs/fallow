### Breaking

- **Duplication detection uses exact AST tokens by default.** Use `structural` for consistent local renames or `loose` to normalize API names and literals. The v3 names remain available as deprecated aliases. Set `normalization.consistentIdentifiers` to `false` to allow inconsistent renames.
- **Duplication skips symlinks and detected test files by default.** Set `duplication.ignoreSymlinks` to `false` to include linked files. Set `duplication.tests.ignore` to `false` to analyze test files. Omit `duplication.threshold` or set it to `null` to disable the gate. Zero permits no duplication.
- **Near matches are advisory.** Read `near_clone_groups` for Type-3 matches. They do not affect duplication statistics, gates or the health score.
- **Clone fingerprints use 16 hex digits.** Update reviewed keys from `fallow dupes --format json`. Regenerate duplication baselines with `--save-baseline`. A comparison with different detection settings now fails with a diagnostic. (Closes [#5956](https://github.com/fallow-rs/fallow/issues/5956))
