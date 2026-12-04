### Fixed

- **The JSON examples in the shipped skill now show the current `schema_version` of each command.**
  Before, the examples for `dead-code`, `dupes`, `fallow` without a subcommand, `audit`, `health`, `security`, `flags`, `architecture` and `agent install` showed values from older releases.
  An agent that gated on these values rejected the output of the installed version.
  `npm run check:emitted-versions` now compares each numeric `schema_version` in the skill with the output schema, and fails on an example that it cannot identify.
  `npm run sync:emitted-versions` rewrites a stale value.
  The `security` reference now documents `fallow security survivors`, its flags and the `fallow-security-verdict/v1` verdict file.
  Thanks to [@cr101](https://github.com/cr101) for the report.
  (Closes [#5780](https://github.com/fallow-rs/fallow/issues/5780))
