### Added

- **`fallow mutation` marks a survivor that got no retry.** A `survived` or `timeout` mutant that got no retry, because the time budget ended first, now has `unretried: true` in the JSON report. `runner.worker_modes.checks.timeouts` gives the number of worker checks that gave no answer.
  (Refs [#5542](https://github.com/fallow-rs/fallow/issues/5542))

### Fixed

- **A worker check of `fallow mutation` no longer runs past the time budget.** A check of the Vitest worker mode sent the setup timeout as its test timeout, and the scheduler waited for it up to two setup timeouts. A test that waits forever in a shared worker so held a worker for minutes, and a budgeted run could end long after its budget, with no retry for its survivors. A check now takes its test timeout from the dry-run time of its tests, and the scheduler stops it at the time budget. A check with no answer counts as a failed check, so its sets run with a new worker for each test file and no verdict changes.
  (Closes [#5542](https://github.com/fallow-rs/fallow/issues/5542))
- **A shared Vitest worker of `fallow mutation` now runs the order that its check proved.** Vitest runs the test file that failed in the last run first, so the second round of a worker check could pass in another order than the first, and a later shared run could use a third order. The companion now runs the test files of each check round and each shared run in a fixed order. A test file that bail stops before it starts no longer reports the result of its earlier run, for example a test timeout of a check, as a result of the mutant run.
  (Refs [#5542](https://github.com/fallow-rs/fallow/issues/5542))
