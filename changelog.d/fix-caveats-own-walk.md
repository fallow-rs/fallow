### Fixed

- **A dead-code finding now has the same `reachability_caveats` in each combined run.** With a production mode for one analysis, for example `fallow --production-duplication`, the caveat `incomplete-import-graph` could appear in one run and not in the next run. This happened when the project had a file that fallow skips, such as a very large test file. Each finding now has the caveats of its own analysis. (Closes [#7022](https://github.com/fallow-rs/fallow/issues/7022))
