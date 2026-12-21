### Fixed

- **MCP server rejects unsupported analyses on Cargo-only roots with a typed error.** Combined `analyze` and JavaScript-only tools now return `FALLOW_RUST_UNSUPPORTED_TOOL` instead of empty TypeScript reports, and name the supported Rust analyses. Mixed roots and config-only queries keep working.
- **MCP Rust route validates `cargo-fallow` JSON reports on exit 0 and exit 1.** Empty, whitespace, malformed, non-object, version-only, and error-on-exit-0 outputs now fail with `FALLOW_RUST_INVALID_REPORT` instead of succeeding.
- **MCP Code Mode rejects non-finite numbers in snippet return values.** `code_execute` now fails on `NaN`, `Infinity`, and `-Infinity` at any depth without evaluating getters twice, while preserving `null` values.
