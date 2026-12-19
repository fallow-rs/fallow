### Fixed

- **A combined run no longer loses `source-read-failure` and `source-parse-degraded`.** With a production mode for one analysis, for example `fallow --production-health`, a run could fail to report an unreadable file. The order of the diagnostics also changed between runs. Each run now reports both diagnostics, and the order stays the same. (Closes [#7014](https://github.com/fallow-rs/fallow/issues/7014))
