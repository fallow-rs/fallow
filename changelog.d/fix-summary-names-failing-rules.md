### Fixed

- **`--format github-summary` shows the comment findings that fail a gate.**
  The `duplication` summary lists invalid suppression markers and stale
  suppressions. The `health` summary lists invalid threshold overrides. When the
  `health-findings` gate fails on a finding that the summary does not list, for
  example with `--score` or for a styling finding, the summary says so. The
  summary of bare `fallow` counts the two duplication findings. Before, a job
  could fail while its summary reported no finding.
  (Closes [#7503](https://github.com/fallow-rs/fallow/issues/7503))
