### Breaking

- **Shared analysis options now require a command that uses them.** For example, `fallow trace --dependency` rejects `--workspace` because the trace covers the whole project. Invalid combinations exit 2 before the command runs. Preview script and CI changes with `fallow migrate v4`. The preview also flags production options that take effect under [#6898](https://github.com/fallow-rs/fallow/pull/6898) and type-aware options on file inspection under [#6897](https://github.com/fallow-rs/fallow/pull/6897). [#6884](https://github.com/fallow-rs/fallow/issues/6884)
- Explicit type-aware settings require a selected analysis that uses them on the CLI, MCP and Node, including when a combined run selects only duplication or an audit skips dead code.
- On a bare run, `dead-code` in an analysis list no longer includes the architecture report. Add `architecture` to the list to keep the version 3 result.
