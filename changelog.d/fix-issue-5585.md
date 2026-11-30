### Fixed

- **The JSON output of a type-aware `fallow` run with health now always has the type-coupling report.** A run with `--type-aware` and health asks for type coupling in the same companion process as dead code, so each project gets one Program build. Before, the JSON put the report only at `_meta.check.type_aware.type_coupling`. With `--only health`, the run computed the report and showed it in the human output, but the JSON did not have it. The JSON now also gives the type-aware data of health at `_meta.health.type_aware`. The GitHub Action and the GitLab template read this path for the `type-aware-require: complete` gate. Before, the Action failed a complete `--only health` run, and the GitLab template did not see an incomplete one.
  (Closes [#5585](https://github.com/fallow-rs/fallow/issues/5585))
  Thanks [@PedroMartpico](https://github.com/PedroMartpico) for the report.
