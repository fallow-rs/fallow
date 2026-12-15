### Fixed

- **Type-aware traces and symbol impact now report the completeness gate in
  JSON.** The CLI, programmatic API and MCP identify type-aware runs and
  report exit code 1 when a required proof is incomplete. Report-only mode
  keeps the partial proof and failed verdict with exit code 0.
  (Fixes [#6672](https://github.com/fallow-rs/fallow/issues/6672))
