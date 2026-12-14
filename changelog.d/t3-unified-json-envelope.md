### Breaking

- **JSON reports use protocol version 1 and integer schema version 1.** Read
  findings from `findings` and counts from `summary.by_rule`. Use the singular
  `rule` to select the type of `details`. The combined report uses `dead_code`.
  Audit reports use `dupes` and `health`. Read baseline status at the root.
  `fallow report --from` also accepts saved v3 reports.
  ([#6401](https://github.com/fallow-rs/fallow/issues/6401))
