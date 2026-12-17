### Added

- **Preview the upgrade to Fallow 4 with `fallow migrate v4`.** Review the changes, then use `--write` to update project files. Use `--preserve-v3-defaults` to keep version 3 rule settings.
- **Use `--fail-on-findings` to fail an audit on counted warnings.** The config accepts `audit.failOnFindings`. MCP accepts `fail_on_findings`. The previous names still work.
- **Use `--no-findings-gate` to disable the default findings gates.** Set `findings-gate` in the GitHub Action or `FALLOW_FINDINGS_GATE` in GitLab CI to `false`. Explicit thresholds still apply.
