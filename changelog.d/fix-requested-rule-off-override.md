### Fixed

- **`--only-rules` no longer says that a rule is off when an override runs it.** Some rules of `fallow dead-code` and `fallow duplication` also run when `rules` sets them to `off` and an entry in `overrides` turns them on, for example `low-signal-test`, `constant-parameter` and `test-only-export`. A run with `--only-rules` for such a rule reported findings together with the note `requested-rule-off`. The note now appears only when no analyzed file has the rule on, or when production mode skips the check. The CLI, MCP and Node have the fix.
