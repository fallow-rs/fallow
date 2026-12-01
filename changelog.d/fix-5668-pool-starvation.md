### Fixed

- **`fallow audit` and the combined run no longer hang with one or two threads.**
  The test-side import scan of a production run and the work that runs beside
  the parse start a helper thread from a pool worker. The helper queued work on
  the pool while the worker kept its slot, so with `--threads 1` or
  `--threads 2` no worker was left to run that work, and the run stalled
  without output. A waiting worker now runs pending pool work until its helper
  thread finishes.
  (Closes [#5668](https://github.com/fallow-rs/fallow/issues/5668))
