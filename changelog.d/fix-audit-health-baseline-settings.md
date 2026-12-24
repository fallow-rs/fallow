### Fixed

- **`fallow audit` accepts a health baseline when the config sets `health.crapCoverage: "measured"`.** The audit always uses the static estimate for this setting, but it refused each baseline that `fallow health` saved with `measured` and exited 2.
- **A health baseline applies with and without type-aware analysis.** With `typeAware.enabled: true`, `fallow migrate v4 --write` recorded `type_aware: true` in the health baseline. `fallow audit`, and `fallow health` without the companion, then refused the file and exited 2. Type-aware analysis changes no complexity finding, so Fallow no longer compares this value for a health baseline.
