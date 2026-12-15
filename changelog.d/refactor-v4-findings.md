### Breaking

- **Use `--fail-on-findings` to enforce the finding count.** Read `total_findings` in JSON reports and regression baselines. The Action uses `fail-on-findings` and returns `findings`. GitLab uses `FALLOW_FAIL_ON_FINDINGS`.
- Read `rules` in version 2 of the capability manifest and CLI reference. Use `fallow://rules` and pass `rule` to the MCP explanation tool. Pass `only_rules` to the MCP analysis tool.
