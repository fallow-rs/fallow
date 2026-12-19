### Fixed

- **The released `fallow` skill describes the v4 report.** The audit workflow
  told agents to read one array per rule, for example `unused_files`. A v4
  report has no such array. The skill now names `findings`, `summary.by_rule`
  and the row fields `rule`, `location` and `details`.
