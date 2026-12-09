### Added

- **`fallow mutation --repeat-dry-run` finds nondeterministic tests before the mutant runs.**
  The flag is off by default and has no configuration key.
  With this flag, Fallow dry-runs the test files a second time in new companions before any mutant runs.
  A test that passed becomes a baseline failure with `nondeterministic:` if it fails, has a new duplicate id, or reaches another mutant set.
  Fallow excludes baseline failures from every mutant run path and from the kill matrix.
  A mutant stays static only when both dry runs reach it at module load, and Fallow rejects `--reach-selection check` with exit code `2`.
  (Closes [#5994](https://github.com/fallow-rs/fallow/issues/5994))

### Fixed

- **A stored kill of `fallow mutation` counts only when its killing tests still pass.**
  This rule applies to every mutation run.
  A stored kill now counts only when the tests that killed the mutant still pass in the current dry run.
  The cache key covers only the tests of the first run and omits tests from a wider survivor retry.
  Before this fix, a cached kill from a retry test that a control run dropped still resolved a mutant.
  Fallow now runs that mutant again.
