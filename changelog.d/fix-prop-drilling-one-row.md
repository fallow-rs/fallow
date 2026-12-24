### Fixed

- **A prop-drilling chain has one row in bare `fallow` and `fallow audit`
  JSON.** The `dead_code` section has the row. The `health` section has only the
  chains that `dead_code` does not report, for example when the run skips dead
  code. Before, both sections had the row, and `summary.total_findings` counted
  it two times. `fallow health` does not change.
  (Closes [#7505](https://github.com/fallow-rs/fallow/issues/7505))
