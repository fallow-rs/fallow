### Fixed

- **`fallow mutation` no longer counts a kill by an error that also occurs
  without the mutant.** A test can throw because of the mutant, or because the
  host has no free network port. Fallow checked such a kill only under host
  load, so a run on a quiet host could report false `killed` mutants and a score
  that was too high. Now the killing test must pass in a later run without the
  mutant. When it fails there, the mutant runs again without that test, or its
  status is `runtime_error` with an `unproven-kill` entry in `errors[]`. The
  `--min-score` gate counts such a mutant as a survivor, so a run with only such
  kills fails the gate at 0%. The gate entry gives their number in
  `observed_adjustment`, and the GitHub Action shows the score that the gate
  compared. When the time budget ends before the check, the mutant is `pending`,
  and the report gives the number of such mutants. One check covers all such
  kills of a test file. A short run gets one more run of each of these test
  files. In a longer run, the checks between the mutant runs use at most 5% of
  the time. Fallow does not check a kill by an assertion failure.
  (Closes [#7324](https://github.com/fallow-rs/fallow/issues/7324))
- **A mutant that did not run because its tests no longer pass is `pending`.**
  When a test file failed in a restarted runner process, its mutants were
  `runtime_error`. The run now gives them the reason `no-passing-test` and
  states their number, so you can see that the score is not complete.
