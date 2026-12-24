### Fixed

- **`fallow mutation` finds the tests of the runner that `mutation.runner` names.** With `node-test`, `bun-test` or `vitest` in the config, but no test script and no runner dependency in `package.json`, the plan had no test file. The run was complete with exit code 0, and each mutant had no coverage. The plan now uses the default test files of the runner. When Fallow finds no test file, the output names the settings that select the test files. (Closes [#7306](https://github.com/fallow-rs/fallow/issues/7306))
