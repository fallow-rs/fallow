### Fixed

- **`fallow config show --resolved` reports accurate `production` provenance when a config file exists.** It reports `default` (`production-off`) when a config file omits `production` or a per-analysis key. It cites the supplying local file or remote URL for explicit `production: false` values and `extends` chains.
