### Fixed

- **`facts.imports` now deduplicates dynamic import rows expanded from local loader helpers.**
  Dynamic import entries that share a non-empty span and source merge into one row with distinct destructured names, and keep `["*"]` when any call site uses whole-module access.
  (Closes [#7707](https://github.com/fallow-rs/fallow/issues/7707))
