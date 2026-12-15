### Added

- **v3 accepts the v4 names for duplication and findings.** `fallow
  duplication` runs `fallow dupes`, and `--fail-on-findings` is the same flag
  as `--fail-on-issues`. The config keys `duplication`, `audit.duplication`,
  `production.duplication`, `baselines.duplication` and
  `baselines.dead_code` work next to their v3 names. A config source that
  sets one key in both spellings fails with exit code 2. The mode values
  `exact` and `loose` work as `mild` and `semantic`. The v3 names keep
  working, and the JSON report does not change.
- **`duplicates.ignoredClones` accepts the full clone key.** A key in the
  form `dup:<16hex>:<count>`, which v4 and `fallow migrate v4` write, hides
  the same clone group as its short v3 form.
