### Fixed

- **A Vitest timeout no longer leaves a reused worker active for the next mutant.**
  Fallow closes the worker so that a pending promise cannot affect later tests.
  (Closes [#6809](https://github.com/fallow-rs/fallow/issues/6809))
