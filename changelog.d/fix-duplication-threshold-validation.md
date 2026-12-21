### Fixed

- **`fallow duplication --threshold`, config files, and programmatic APIs reject non-finite and out-of-range percentages.** All surfaces require a finite number from `0` to `100` and preserve `0` as a strict gate. TOML config loading also rejects `nan`, `inf`, and `-inf` across TOML float fields before JSON conversion.
