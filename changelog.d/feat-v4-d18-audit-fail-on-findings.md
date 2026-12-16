### Changed

- **Use `fallow audit --fail-on-findings` to fail on counted warnings.**
  Replace `audit.failOnWarnings` with `audit.failOnFindings`. Use
  `failOnFindings` in Node and `fail_on_findings` in MCP. The GitHub Action
  and GitLab use the same switch as other commands. Run `fallow migrate v4`
  to update scripts and config files. Use `--preserve-v3-defaults` to keep
  the v3 verdict for audit commands with `--fail-on-issues` or `--ci`.
  (Closes [#6785](https://github.com/fallow-rs/fallow/issues/6785))
