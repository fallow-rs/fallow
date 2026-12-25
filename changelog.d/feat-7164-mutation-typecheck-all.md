### Added

- **`fallow mutation --typecheck=all` checks each covered mutant before its tests.**
  A mutant with a new type error gets the status `compile_error` and runs no
  test. The other mutants run their tests. A survivor is not checked again.
  When the type check fails, the tests run as usual.

  The config key `mutation.typecheck` also accepts `"survivors"` and `"all"`.
  `--typecheck` without a value still checks the survivors only. The report
  adds `typecheck.mode` and the counts of the check before the tests. A mutant
  that ran no test has `rejected_before_tests: true`. With `--kill-matrix`,
  such a mutant makes the matrix evidence incomplete.
  (Closes [#7164](https://github.com/fallow-rs/fallow/issues/7164))
