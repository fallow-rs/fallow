### Added

- **`fallow mutation --reach-audit` checks the static test map.**
  The dry run runs each test file that the runner lists and bypasses the dry-run cache.
  The JSON report lists the paths that the static map missed in `reach_audit.unplanned_edges`.
  Each affected mutant keeps its measured status and gets the `unplanned-reach` note.
