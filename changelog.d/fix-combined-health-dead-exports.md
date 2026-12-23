### Fixed

- **A combined run and an audit through MCP and Node count the unused exports of unused files in the health metrics.** They left these exports out, because the dead-code section hides them in `cascade_hidden`. `dead_exports` and `dead_export_pct` were then lower than in the CLI. They now have the same value as in the CLI, and `showCascade` does not change it. The health score uses this percentage, so the score of such a run can be lower than before. (Closes [#7445](https://github.com/fallow-rs/fallow/issues/7445))
