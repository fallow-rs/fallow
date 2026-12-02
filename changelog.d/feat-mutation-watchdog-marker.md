### Added

- **`fallow mutation` marks a run that the watchdog stopped.** An entry of the `attempts` array now has `watchdog: true` when the watchdog stopped that run before the runner gave a result. A test timeout of the runner has no `watchdog` field. When the watchdog stopped a `timeout` mutant in each run, the human output gives a `Watchdog:` line. A hang and high host load can both cause this, so the line tells you to run again with a lower `--concurrency`, or on a host with less load. The score does not change.
  (Refs [#5561](https://github.com/fallow-rs/fallow/issues/5561))
