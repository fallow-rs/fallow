### Fixed

- **The MCP output limit evaluation now exercises recovery.** The full report exceeds the fixture's limit, and the retry returns both unused export names.
  (Closes [#7788](https://github.com/fallow-rs/fallow/issues/7788))
