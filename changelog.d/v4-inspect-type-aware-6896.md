### Breaking

- **Type-aware settings apply to the entire inspection.** File inspections
  now read `--type-aware`, `--no-type-aware`, `--type-aware-project`,
  `--type-aware-require` and `--report-only`. File and symbol inspections
  read `FALLOW_TYPE_AWARE`, `FALLOW_TYPE_AWARE_PROJECTS` and
  `FALLOW_TYPE_AWARE_REQUIRE`. Each explicit option wins over its variable,
  which wins over config. An MCP server or Node process with
  `FALLOW_TYPE_AWARE_REQUIRE=complete` can now fail calls that used to pass.
- **Enable analysis before supplying projects or a policy.** Both inspection
  targets now exit 2 when you pass `--type-aware-project` or
  `--type-aware-require` while analysis is off. The same applies to
  `audit` with only health or only duplication and to `config baselines prune`
  with only duplication. With analysis off, an explicit `--type-aware-require`
  policy now gives exit 2 on `health`, `fix`, `project suppressions`, a bare
  run with only health or only duplication, and `config baselines prune`
  with only health. With that policy and analysis off, `watch` now exits 2
  at startup instead of starting the watcher. MCP and Node calls to
  inspect, analyze or audit that relied on implied enabling now get an
  input error. Set `type_aware: true` in MCP or `typeAware.enabled`
  to `true` in Node. The MCP parameter references describe this rule,
  and combined analysis accepts all three settings. A project list or
  policy from the environment or config leaves disabled analysis off.
- **Every selected tsconfig must exist.** MCP and Node analyze, audit and
  inspect now reject an explicitly named tsconfig that they previously
  skipped. With analysis on, the CLI, MCP and Node also reject missing
  entries in the selected environment or config list. A single missing
  entry changes exit 0 under `best-effort` and exit 1 under `complete`
  to input error 2. A valid entry alongside it can no longer hide the
  missing project. Correct the path or remove the entry.
- **Inspection follows the dead-code completeness policy.** With a missing
  companion, a symbol inspection under `best-effort` now returns syntactic
  findings and a warning instead of exiting 2 as in 3.59. Use
  `--type-aware-require complete` to keep that failure. A file inspection
  with a missing companion under `complete` now exits 2 instead of returning
  a section error and exit 0. Incomplete evidence under `complete` fails
  the `type-aware-require` gate unless `--report-only` is set.
  The `inspect` report includes `gate_outcomes` for `type-aware-require`
  and `type-aware-fallback` when they apply and omits the field otherwise.
  [#6896](https://github.com/fallow-rs/fallow/issues/6896)

### Fixed

- An audit can name a tsconfig added by the change. The base comparison
  skips projects that did not exist yet and names them in one warning.
  Findings in their files can count as inherited. The completeness gate checks the
  head evidence. [#6896](https://github.com/fallow-rs/fallow/issues/6896)
