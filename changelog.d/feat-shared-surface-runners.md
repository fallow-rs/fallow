### Added

- **Use `guard` and `inspect` from Node.** Check the rules for a proposed file or inspect a file or symbol. Set `kind: "brief"` on `audit` for a review brief.

### Changed

- **MCP runs offline analysis in process.** MCP and Node use the CLI analysis runners for baselines, regression checks, grouping and health gates. Cloud reads, feedback and telemetry use signed extensions.
