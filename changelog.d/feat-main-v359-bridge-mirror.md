### Added

- **`fallow audit --fail-on-findings` fails an audit on counted warnings.** It is the version 4 name of `--fail-on-warnings`. The config accepts `audit.failOnFindings`, and the MCP `audit` tool accepts `fail_on_findings`. The previous names still work.
- **Use `--no-findings-gate` to disable the default findings gates.** Set `findings-gate` in the GitHub Action or `FALLOW_FINDINGS_GATE` in GitLab CI to `false`. Explicit thresholds still apply.
