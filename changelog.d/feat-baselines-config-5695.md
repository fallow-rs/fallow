### Added

- **A top-level `baselines` config section names the baseline file of each analysis for every command.**
  `baselines.deadCode`, `baselines.health` and `baselines.dupes` hold paths relative to the project root.
  `fallow dead-code`, `fallow architecture`, `fallow health`, `fallow dupes`, the bare `fallow` run, `fallow audit` and `fallow baselines prune` read the matching file when no baseline flag is given.
  A baseline flag overrides the key for one run.
  A file that does not exist fails the run with exit code 2 and the `--save-baseline` command that creates it.
  A run that saves a baseline does not read that baseline from the config.
  A new global `--no-baseline` flag turns the config baselines off for one run, so the report shows every finding.
  The typed API runners and the MCP tools on their typed route do not apply the section yet: the API returns `FALLOW_CONFIG_BASELINE_UNSUPPORTED`, and the MCP tools run the CLI instead.
  Older fallow versions reject the key as unknown, so set `minimumVersion` together with it.
  Thanks [@cloud-walker](https://github.com/cloud-walker) for the proposal.
  (Closes [#5695](https://github.com/fallow-rs/fallow/issues/5695))

### Deprecated

- **`audit.deadCodeBaseline`, `audit.healthBaseline` and `audit.dupesBaseline` are deprecated in favor of the `baselines` section.**
  `fallow audit` and `fallow baselines prune` still read them when the matching `baselines` key is not set, until the next major version.
  When both keys name different files, fallow uses the `baselines` key and prints a warning.
  Other commands never read the `audit` keys, so a config that sets only them keeps its current meaning.
