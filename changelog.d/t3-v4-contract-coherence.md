### Breaking

- **Use the report exit code and the effective rule severity.** JSON reports
  include `exit_code`. Dead-code and architecture findings use `error` or
  `warn`. Baseline files and
  regression counts use `dead_code`. Run `fallow migrate v4` to preview
  the changes, then run `fallow migrate v4 --write`. Unattended fixes
  require a reviewed preview with `fallow fix --plan <file>`.
  (Refs [#6408](https://github.com/fallow-rs/fallow/issues/6408),
  [#6401](https://github.com/fallow-rs/fallow/issues/6401) and
  [#6407](https://github.com/fallow-rs/fallow/issues/6407))
