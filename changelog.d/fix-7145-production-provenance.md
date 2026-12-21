### Fixed

- **`fallow config show --resolved` reports accurate `production` provenance when a config file exists.** Config files that omit `production` or omit a per-analysis key now report `default` (`production-off`) instead of citing absent config keys. Explicit `production: false` and `extends` chains cite the config file that supplies each setting.
