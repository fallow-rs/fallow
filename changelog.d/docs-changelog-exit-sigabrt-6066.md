### Fixed

- **CLI exit no longer aborts with `SIGABRT` when background telemetry or update-check TLS requests are in flight.** Fallow now tracks active background TLS threads, stops starting new spooled uploads on shutdown, and waits up to 2 seconds for in-flight requests before process exit destroys `aws-lc` global mutexes. ([#6066](https://github.com/fallow-rs/fallow/pull/6066))
