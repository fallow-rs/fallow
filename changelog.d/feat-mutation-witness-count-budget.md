### Changed

- **The witness search of `fallow mutation` checks `--time-budget` only between tasks.**
  When `fallow mutation --record-args values` runs with `--time-budget`, it starts a task only when one minute remains for each recorded input.
  After a task starts, the run replays its recorded inputs up to the first witness, timeout, or export that is not callable.
  The wall clock no longer stops replay mid-task, so `verdict` and `inputs_checked` depend only on the inputs and calls.
  The 5 second call limit stays a wall clock and gives `timeout`, which is never a witness.
  Runs without `--time-budget`, JSON fields, flags, defaults, and exit codes do not change.
  (Refs [#5994](https://github.com/fallow-rs/fallow/issues/5994))
