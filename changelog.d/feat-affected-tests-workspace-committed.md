### Added

- **`fallow list --affected-tests --committed-only` reads only the commits since the merge base.** Changes in the working tree and untracked files do not count. A pre-push hook can then select the tests for the commits that it pushes, and a local edit does not add tests. ([#6300](https://github.com/fallow-rs/fallow/issues/6300))
- **`fallow list --affected-tests --workspace <NAME>` lists the tests of one package.** Stdout gives each test path relative to the package root, so a runner that starts in the package directory, for example `pnpm -F web exec vitest run`, finds the files. Each row of `affected_tests.tests` in the JSON output has a new `workspace` field with the name of the package that holds the test. ([#6299](https://github.com/fallow-rs/fallow/issues/6299))
