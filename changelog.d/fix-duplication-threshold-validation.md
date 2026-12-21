### Fixed

- **`fallow duplication --threshold`, config files, and programmatic APIs reject non-finite and out-of-range percentages.** All surfaces require a finite number from `0` to `100`. Zero stays a strict gate, and TOML `nan` or `inf` values fail before JSON conversion.
