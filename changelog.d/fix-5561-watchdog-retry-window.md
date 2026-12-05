### Fixed

- **`fallow mutation` gives the retry of a watchdog timeout a window that fits the host load.** Under very high host load, the watchdog could stop a mutant that a test kills on a quiet host, in the first run and in the doubled retry. The mutant was then `timeout` in place of `killed`. Before the retry of a watchdog timeout, the retry companion now runs the same tests with no active mutant. When twice the window of that measured time is wider than the doubled window, the retry gets it. The control run waits at most 8 times the doubled watchdog wait, and neither run passes the `--time-budget` deadline. A control run with no result keeps the doubled window.
  (Closes [#5561](https://github.com/fallow-rs/fallow/issues/5561))
