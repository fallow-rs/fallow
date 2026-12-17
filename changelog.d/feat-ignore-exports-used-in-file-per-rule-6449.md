### Added

- **Choose which export rules ignore uses in the declaring file.** With
  `test-only-exports` enabled, set `"ignoreExportsUsedInFile": { "testOnlyExports": true }`
  to allow locally used helpers that tests import. `unused-exports` still reports
  locally used helpers that no other file imports. Set `unusedExports` instead
  for the reverse. Boolean, `type` and `interface` settings keep their meaning.
  Thanks [@samettttt](https://github.com/samettttt) for the report.
  (Closes [#6449](https://github.com/fallow-rs/fallow/issues/6449))
