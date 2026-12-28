### Added

- **`fallow mutation --compare` can fail a run that loses killed mutants.** Add
  `--fail-on-regression` to compare with a saved report as a gate. The run
  exits 1 when a mutant that the saved report detects now survives or has no
  coverage, for example after a pull request removes its only killing test. The
  gate gives no verdict and exits 2 when the two runs are not comparable: a
  production file changed, a mutant is missing or has no test result, a killing
  test is flaky, or a run is not complete. The error and `compare.gate` give
  each reason. A pass does not prove that a removed test is safe to delete.
  (Closes [#7818](https://github.com/fallow-rs/fallow/issues/7818))
