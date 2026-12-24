### Fixed

- **`fallow audit --ci` does not fail on a complex function in a test file.**
  The report said that audit does not gate the finding, but `--ci` and
  `--fail-on-findings` failed the run on it. The finding stays in the report as
  `warn`. Use `--gate-test-files` to gate it. The
  human report also no longer says that `--worsened error` gates such a finding.
