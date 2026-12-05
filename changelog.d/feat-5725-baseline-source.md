### Added

- **The MCP analysis tools can turn the config baselines off, and `baseline_staleness` names the source of the baseline.**
  - `analyze`, `check_health`, `find_dupes`, `check_architecture`, `audit`, `check_changed` and the code-mode `combined` call accept `no_baseline: true`. The tool then passes `--no-baseline` to the CLI and reports every finding. The tool guides say that a `baselines` key hides findings by default.
  - `baseline_staleness` has a new optional `source` field: `flag`, `config` or `audit_config`. The CLI writes it on every command that loads a baseline, and on each section of the bare run and of `fallow audit`.
  (Refs [#5725](https://github.com/fallow-rs/fallow/issues/5725))
