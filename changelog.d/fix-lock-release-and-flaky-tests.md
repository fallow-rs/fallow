### Fixed

- **Fallow releases four file locks at once when it is done with them.** The locks of the coverage setup, the type-aware setup, the telemetry upload and the telemetry prompt could stay taken for a short time while the same process started a child process. Another run could then report that a setup was still active, or skip an upload. (Closes [#6742](https://github.com/fallow-rs/fallow/issues/6742))
