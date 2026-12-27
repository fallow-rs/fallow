### Added

- **`fallow dead-code --format json` says whether the analysis saw everything.**
  The new root object `analysis_coverage` has `complete` and `blind_spots`.
  Each blind spot gives a `kind`, a `count` and a JSON Pointer to the detail,
  for example the source files that Fallow did not read. Findings, gates and
  exit codes do not change.
