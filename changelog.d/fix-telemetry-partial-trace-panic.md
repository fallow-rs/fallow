### Fixed

- **Debug builds of `fallow dead-code --trace` now exit 1 when a partial
  type-aware trace fails the completeness gate.** The CLI prints the partial
  report and records the finding count without panicking.
  (Closes [#6557](https://github.com/fallow-rs/fallow/issues/6557))
