### Added

- **`fallow mutation` now reports the cause of each timeout mutant.** Each `timeout` mutant in JSON output gets an optional `timeout_cause` field with the value `loop_check` or `clock`. `loop_check` means the loop check stopped a test by thread CPU time, so load from other processes does not move it. `clock` means a wall clock stopped the run, which host load can cause. The JSON summary adds `summary.clock_timeouts`, and the score formula does not change. When `summary.clock_timeouts` is above `0`, the human score line shows the clock timeout count and its score points.
  (Refs [#5994](https://github.com/fallow-rs/fallow/issues/5994))
