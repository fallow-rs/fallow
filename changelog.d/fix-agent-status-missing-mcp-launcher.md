### Fixed

- **`fallow setup agent status` reports managed MCP entries with missing launchers as `stale`.** When a fallow-managed MCP entry points to a launcher that does not resolve in the current shell, `status` now reports `stale`, explains the cause, and emits a `mcp-launcher-missing` next action instead of reporting `installed`. (Closes [#7757](https://github.com/fallow-rs/fallow/issues/7757))
