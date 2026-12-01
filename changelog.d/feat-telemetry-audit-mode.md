### Added

- **Telemetry tells the entry points of `fallow audit` apart.** An opt-in `audit` workflow event now has an `audit_mode` field. The value is `gate`, `brief` (`--brief` or `fallow review`), `walkthrough_guide`, `walkthrough`, `walkthrough_validate` (`--walkthrough-file`), or `decision_surface`. The MCP `audit` tool sends `gate`, and the MCP `decision_surface` tool sends `decision_surface`. The field holds a fixed value only. It never holds a path, a flag value, or a command line.
  (Closes [#5698](https://github.com/fallow-rs/fallow/issues/5698))
