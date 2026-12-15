### Added

- **Use separate lists for rules and analyses.** Use `--only-rules` or
  `--skip-rules` with `fallow dead-code` and `fallow architecture`. Supply a
  rule code from the report or a group name. For example, `--only-rules
  unused-dev-dependency` reports unused development dependencies alone.
  Use `--only-analyses` or `--skip-analyses` to choose analyses.

### Breaking

- **Rust callers select individual rules.** Set `DeadCodeOptions.selection`
  or `ArchitectureOptions.selection` to `Selection<RuleSet>`. Use
  `resolve_rule_names` to expand a list of report codes and groups.
