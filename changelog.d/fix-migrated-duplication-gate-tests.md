### Fixed

- **`fallow migrate` keeps the test files in a duplication gate.** An imported config with a `threshold` now gets `duplication.tests.ignore: false`. Version 4 leaves all test files out by default. A gate that failed on copied code in a folder such as `test/` then passed after the migration. (Closes [#7536](https://github.com/fallow-rs/fallow/issues/7536))
