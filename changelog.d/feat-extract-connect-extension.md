### Changed

- **Move network commands into the `fallow-connect` crate.** The default CLI includes `ci`, `cloud`, `feedback`, `telemetry` and type-aware setup. Minimal builds omit the network client. The `network` feature remains an alias for `connect`.
