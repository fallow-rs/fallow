### Changed

- **Rust API in v4.** `fallow-api` no longer re-exports shared types or
  report builders. Import them from `fallow-engine`, `fallow-config`,
  `fallow-types`, `fallow-output`, or `fallow-mutation-runner`.
