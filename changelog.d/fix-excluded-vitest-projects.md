### Fixed

- **`fallow mutation --runner-project` no longer reports the test files of the other Vitest projects as undiscovered.** Before, a run that selected one project ended as `partial` with `test-files-not-discovered` for each static test file of an unselected project. The Vitest companion now lists the test files of the unselected projects, and these files do not count. A static test file that no project lists keeps the warning. Thanks [@Smrtnyk](https://github.com/Smrtnyk) for the report.
  (Closes [#5507](https://github.com/fallow-rs/fallow/issues/5507))
