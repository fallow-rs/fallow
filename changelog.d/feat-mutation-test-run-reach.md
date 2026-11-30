### Added

- **The test step gives the dry-run facts and the reach record of a run with reach selection.** Before, `fallow mutation test-run` ran the tests without facts when `--reach-selection` was `on` or `check`. Now the test step also records the reach probes of each test file. The mutation run uses the facts and writes the reach record of each test file whose facts it used, so the first run of a pull request needs no full dry run. A test file that cannot prove that it has each of its probes, or that has a skipped test, gets no record and stays in the next dry run.
  (Closes [#5556](https://github.com/fallow-rs/fallow/issues/5556))
