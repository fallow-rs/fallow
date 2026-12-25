### Added

- **An empty `health` or `security` run now says when the config turned off every rule it can report.** `fallow health --coverage-gaps`, `--complexity`, `--css`, `fallow health` and `fallow security` exited 0 with no findings and no reason in this case. They now print one note that names the flag or command and the disabled rules. JSON has the same fact as one `requested-rule-off` entry in `workspace_diagnostics`, with the rule names in the new `rules` array. The MCP tools and the Node API give the same entry. The exit code does not change. A run with one or more eligible rules has no note. (Closes [#6716](https://github.com/fallow-rs/fallow/issues/6716))

### Fixed

- **`--only-rules` no longer says that a security or complexity rule was not checked when an override turns it on.** A rule can be `off` at the top level and `warn` or `error` in `overrides` for some files. Fallow checked these files, but it still reported a `requested-rule-off` entry for each such rule.
