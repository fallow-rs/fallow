### Added

- **Drifted-clone ranking in duplication analysis.** In modes that match diverged copies (`structural`, `loose`, `crossLanguage`, `normalization.*` overrides, and `--near`), fallow computes deterministic raw-token divergence (`drifted` and `drift_score`) and ranks drifted helper copies above token-identical clones. Default `exact` mode ordering does not change.
- **Report-only, non-gating test-harness duplication profile.** Set `duplication.tests.profile` to `"report-only"` or pass `--test-profile report-only` to `fallow duplication` to analyze test files and report test-only clone groups under `test_harness_profile` (`report_only: true`) without affecting production `duplication_percentage`, `--threshold`, `code-duplication` error counts, or `--fail-on-findings` gates.
