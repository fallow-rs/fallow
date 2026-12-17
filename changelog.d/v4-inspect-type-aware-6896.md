### Breaking

- **Type-aware settings apply to the entire inspection.** File inspections
  now read `--type-aware`, `--no-type-aware`, `--type-aware-project`,
  `--type-aware-require` and `--report-only`. File and symbol inspections
  again read `FALLOW_TYPE_AWARE`, `FALLOW_TYPE_AWARE_PROJECTS` and
  `FALLOW_TYPE_AWARE_REQUIRE`. Each explicit option wins over its variable,
  which wins over config. An MCP server or Node process with
  `FALLOW_TYPE_AWARE_REQUIRE=complete` can now fail calls that used to pass.
- **Enable analysis before supplying projects or a policy.** Both inspection
  targets now exit 2 when you pass `--type-aware-project` or
  `--type-aware-require` while analysis is off. MCP and Node calls to
  inspect, analyze or audit that relied on implied enabling now get an
  input error. Set `type_aware: true` in MCP or `typeAware.enabled`
  to `true` in Node. The MCP parameter references describe this rule,
  and combined analysis accepts all three settings. A project list or
  policy from the environment or config leaves disabled analysis off.
- **Inspection follows the dead-code completeness policy.** With a missing
  companion, a symbol inspection under `best-effort` now returns syntactic
  findings and a warning instead of exiting 2 as in 3.59. Use
  `--type-aware-require complete` to keep that failure. A file inspection
  with a missing companion under `complete` now exits 2 instead of returning
  a section error and exit 0. Incomplete evidence under `complete` fails
  the `type-aware-require` gate unless `--report-only` is set.
  [#6896](https://github.com/fallow-rs/fallow/issues/6896)
