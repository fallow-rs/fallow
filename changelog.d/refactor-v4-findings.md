### Breaking

- **Use `--fail-on-findings` to promote warnings to errors.** Read `total_findings` in JSON reports and regression baselines. The Action returns `findings`. Replace the Action input `fail-on-issues` with `findings-gate` and the GitLab variable `FALLOW_FAIL_ON_ISSUES` with `FALLOW_FINDINGS_GATE`.
- Read `rules` in version 2 of the capability manifest and CLI reference. Use `fallow://rules` and pass `rule` to the MCP explanation tool. Pass `only_rules` to the MCP analysis tool.
