### Breaking

- **Use the report code to identify a rule.** The codes
  `coverage-gap` and `weakened-test` replace `coverage-gaps` and
  `weakened-tests`. Run `fallow migrate v4` to preview the changes.
  The version 2 manifest lists `rules`. Use `id` for the code and `only_rules`
  for rule selection. The rows no longer have `aliases`, `config_key`
  or `filter_flag`.
