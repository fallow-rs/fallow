### Added

- **Find type aliases and interfaces used only by tests.** Set
  `testOnlyExports.includeTypes` to `true` and enable `test-only-exports`
  to check types and values in one run. Type findings carry
  `is_type_only: true` in JSON. Existing configurations still check only
  values. Thanks [@samettttt](https://github.com/samettttt) for the report. (Closes [#6448](https://github.com/fallow-rs/fallow/issues/6448))
