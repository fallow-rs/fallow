### Fixed

- **`fallow health --type-coupling` no longer reports complete evidence when no public API entry point resolves.** The coupling scope is the set of public signatures that a package entry point reaches. Before, a package with no `exports`, `main`, `module` or `types` field that selects a source file got an empty scope, a `complete` status, and a passing `--type-aware-require complete` gate. Now each selected TypeScript project with no resolved entry point adds a `no-api-entry-point` omission. The report is then `partial` with a next action, so the complete gate fails. The coupling summary has a new `api_entry_point_count` field, and the human report shows it. The companion wire protocol is now version 12. A companion that `fallow type-aware setup` installed must be set up again.
  (Closes [#5506](https://github.com/fallow-rs/fallow/issues/5506))
  Thanks [@Smrtnyk](https://github.com/Smrtnyk) for the report.
