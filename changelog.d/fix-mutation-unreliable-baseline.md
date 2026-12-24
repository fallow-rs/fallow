### Fixed

- **`fallow mutation` reports a run whose tests lost a resource of the host.**
  Tests that open many short network connections can use each free port of the
  host. Tests then failed without a mutant, and covered mutants became
  `no_coverage` or `survived`. When 5 or more tests fail in a control run
  although they passed in the dry run and in a later run, the report now has
  the error `unreliable-baseline`. A test that never passes a second time in one
  process stays a baseline failure only. A mutant that lost a covering test and that no other
  test detects is then `runtime_error`. With `--min-score` or `--min-coverage`,
  such a run exits `2` with `FALLOW_MUTATION_UNRELIABLE_BASELINE`, so the gate
  does not pass. The report is `partial`, so `--compare` does not accept it.
  Fallow sees the problem only when control runs fail, so a run
  without this error can also have wrong `killed` results
  ([#7324](https://github.com/fallow-rs/fallow/issues/7324)).
  (Closes [#7302](https://github.com/fallow-rs/fallow/issues/7302))
