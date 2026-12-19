### Fixed

- **`workspace_diagnostics` holds only the diagnostics of its own analysis.** Before, one process kept the diagnostics of a project root until it ended. In the MCP server, the Node.js binding and the programmatic API, a duplication result could show a diagnostic of an earlier health run, for example `change-coupling-skipped`. Two analyses that ran at the same time on one root could also mix their diagnostics. Each analysis now has its own list. The output of one CLI command does not change. (Closes [#7009](https://github.com/fallow-rs/fallow/issues/7009))
