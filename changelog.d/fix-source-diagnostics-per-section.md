### Fixed

- **A combined run and watch mode no longer lose `source-read-failure` and `source-parse-degraded`.** With a production mode for one analysis, for example `fallow --production-health`, most runs did not report an unreadable file. The order of the diagnostics also changed between runs. `fallow watch` dropped both diagnostics when a file change left the source files as they were. Each run now reports both diagnostics, and the order stays the same. ([#7014](https://github.com/fallow-rs/fallow/issues/7014))
