### Breaking

- **`fallow audit` rejects an option that the selected report does not read.**
  `--brief` and the walkthrough views exit with code 2 for `--only-analyses`,
  `--skip-analyses`, `--fail-on-weakening` and `--no-fail-on-weakening`. They
  run every analysis and have no weakening gate. `fallow audit` without one of
  these views exits with code 2 for `--mutation-report`. Version 3 ignored
  these options, so a CI job could lose its gate. Run `fallow migrate v4` to
  remove them from scripts and CI files.
  (Closes [#6900](https://github.com/fallow-rs/fallow/issues/6900))

- **Bare `fallow` reads the health and duplication baselines from the config
  only.** `--health-baseline` and `--dupes-baseline` on a bare run exit with
  code 2. Set `baselines.health` or `baselines.duplication` in the config, or
  run `fallow health --baseline <PATH>` or
  `fallow duplication --baseline <PATH>`. On `fallow audit` and
  `fallow config baselines prune`, `--dupes-baseline` is now
  `--duplication-baseline`. `fallow migrate v4` renames that option and lists
  each bare command for a manual edit.
  (Closes [#6901](https://github.com/fallow-rs/fallow/issues/6901))
