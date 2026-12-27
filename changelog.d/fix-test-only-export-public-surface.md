### Fixed

- `test-only-export` keeps declarations and re-exports on kept package entry points, `@public` barrels, and `publicPackages` surfaces. Saved baseline entries for dropped findings become stale; run `fallow config baselines prune` to remove them.
