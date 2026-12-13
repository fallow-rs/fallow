### Fixed

- **Keep `project_config_hash` stable across workspace candidate changes**: In auto mode (without `typeAware.projects` or `--type-aware-project`), the type-aware sidecar now opens the conventional `tsconfig.json` of each declared workspace and each in-root project referenced from `tsconfig.json`, alongside the root `tsconfig.json`. Resolving the last type-aware candidate in one workspace no longer drops that workspace from `project_config_hash` or invalidates dead-code baselines and `baselines prune`. (Closes [#6373](https://github.com/fallow-rs/fallow/issues/6373))
