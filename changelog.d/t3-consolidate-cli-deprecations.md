### Breaking

- **Use the v4 commands.** Run `fallow schema config`, `fallow schema plugin`,
  `fallow schema rule-pack`, `fallow trace error` and `fallow config cache status`,
  `prune` or `clear`. Use `agent install` or `hooks install` for hooks.
  Use `dead-code`, `audit --brief` and `--format`. Remove `--branch` from
  hook setup. Pass duplication and health options to `dupes` and `health`.
  Hotspots, change coupling and change dispersion use 12 months by default.
- **Update configuration and types.** Use `workspaces.patterns`, `warn` and
  `off`. Plural rule keys remain valid. Get current clone fingerprints from
  `fallow dupes --format json`. Use the generated TypeScript finding types
  and the schema version type for each report.
  ([#6403](https://github.com/fallow-rs/fallow/issues/6403))
