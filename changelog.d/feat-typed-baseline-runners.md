### Changed

- **The programmatic API, the Node binding and the MCP tools apply the `baselines` config section.**
  - `fallow_api::run_dead_code`, `run_architecture`, `run_circular_dependencies`, `run_boundary_violations`, `run_health`, `run_duplication`, `run_combined` and `run_audit` load the baseline that `baselines.deadCode`, `baselines.health` or `baselines.dupes` names, as the CLI does. They hide the findings of the file and report `baseline_staleness` with `source: "config"`. `run_audit` also reads the `audit.*Baseline` keys, with `source: "audit_config"`.
  - Before, these runners returned `FALLOW_CONFIG_BASELINE_UNSUPPORTED` or `FALLOW_AUDIT_BASELINE_UNSUPPORTED`, and the MCP tools ran the CLI instead. These codes are gone. A project with a `baselines` section now stays on the faster typed route.
  - A config key that names a missing file fails the run with `FALLOW_CONFIG_BASELINE_MISSING` and exit code 2. The context is the key, for example `baselines.deadCode`.
  - `AnalysisOptions::no_baseline`, the Node option `noBaseline` and the MCP parameter `no_baseline` turn the section off for one call, as `--no-baseline` does.
  (Closes [#5725](https://github.com/fallow-rs/fallow/issues/5725))
