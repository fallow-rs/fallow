### Fixed

- **Fallow no longer crashes when it cannot write to stderr.** Before, a command such as `fallow dead-code 2>&1 | head -1`, or a stderr on a full disk, could stop the run with exit code 134 and without the full report. A failed write to stderr now has no effect on the exit code or on the report on stdout. The MCP server and the LSP server have the same fix. (Closes [#7486](https://github.com/fallow-rs/fallow/issues/7486))
