### Added

- **`fallow mutation` reports the worker checks.** `runner.worker_modes.checks` gives the number of `check_workers` requests (`requests`) and their time (`duration_ms`), next to the mutant runs of each worker mode.
  (Refs [#5526](https://github.com/fallow-rs/fallow/issues/5526))

### Performance

- **`fallow mutation` skips a worker check that cannot pay back.** The Vitest companion checks a set of test files before its runs share a worker. A check costs about two runs of the tests of the set, and a shared or reused run saves at most the setup of its files. The first check of a set now starts only when the jobs of the set that did not start yet can save more than that, and a mutant that runs as parts no longer counts for the set of the whole mutant. On a project with 40 slow test files, this removes one check of 81 s and makes the mutant phase 41 % shorter. A set whose check failed is no longer checked again when the retry phase adds tests to it. A set with no valid check result runs isolated, as before, so no verdict changes.
  (Closes [#5526](https://github.com/fallow-rs/fallow/issues/5526))
