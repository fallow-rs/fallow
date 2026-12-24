### Fixed

- **A duplication baseline works with each `--threshold`.** `fallow duplication --baseline <file> --threshold 5` exited 2 when the baseline had another limit. The limit does not change the clones that the analysis finds, so the comparison now ignores it. A baseline from an earlier version works without a change. (Closes [#7500](https://github.com/fallow-rs/fallow/issues/7500))
- **`fallow migrate v4` names each command with options that its baseline does not have.** A converted baseline has the settings of the config. A command with an option such as `--min-tokens`, `--skip-local` or `--max-cyclomatic` then exited 2. The migration now prints the command that saves this baseline again with the same options. (Closes [#7500](https://github.com/fallow-rs/fallow/issues/7500))
