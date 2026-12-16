### Added

- **Use `--no-findings-gate` to report findings and enforce explicit gates.**
  Set `findings-gate: false` in the GitHub Action or `FALLOW_FINDINGS_GATE: "false"`
  in GitLab CI. Use `fail-on-findings` or `FALLOW_FAIL_ON_FINDINGS` to make
  warnings fail the run. Node and MCP support both options.
  (Closes [#6781](https://github.com/fallow-rs/fallow/issues/6781))
