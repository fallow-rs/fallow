### Added

- **Dead-code findings say when their confidence is low.** An unused-file,
  unused-export or unused-type finding in a place where fallow is less sure now
  has `confidence: "low"` and a `confidence_reasons` list in its JSON `details`.
  `generated_file` means that the path or the header marks generated code.
  `off_graph_consumer_dir` means that the file is in a directory that tools
  often read without an import, such as `fixtures`, `e2e` or `examples`. Each
  finding stays in the report at the same position, and the severity and the
  exit code do not change. A finding without a reason has no new field.
  The extraction cache has a new version, because it now stores the header
  result. The first run after the upgrade parses each file again.

### Fixed

- **`fallow fix` reads only directory names for the off-graph rule.** A file
  such as `bin/e2e` has the name of an off-graph directory, but it is not in
  one. `fallow fix` no longer withholds its export removals for that reason.
