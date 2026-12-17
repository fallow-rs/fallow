### Added

- **`audit.approvedDependencies` approves one reviewed package addition for the `added-dependency` rule.** An entry matches the exact `package` name, and optionally a `manifest` path and a `section`. An optional `reason` records the review. The rule still reports other new packages in the same manifest. Thanks [@avidianity](https://github.com/avidianity) for the report. (Closes [#6372](https://github.com/fallow-rs/fallow/issues/6372))
