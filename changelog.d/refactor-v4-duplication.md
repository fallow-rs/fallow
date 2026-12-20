### Breaking

- **Use `fallow duplication` to find clone groups.** The command, analysis name, report kind, report sections and baseline section change from `dupes` to `duplication`. Rename the `duplicates` config section to `duplication`. Use `audit.duplication`, `production.duplication`, `baselines.duplication` and `FALLOW_PRODUCTION_DUPLICATION`. Clone fingerprints and instance counts stay the same.
- The first audit rebuilds the base snapshot because the cache key now uses `duplication`.
