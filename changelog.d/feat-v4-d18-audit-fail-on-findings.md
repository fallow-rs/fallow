### Breaking

- **`fallow audit --fail-on-findings` and `fallow audit --ci` now fail the
  verdict on counted warnings.** Each finding keeps its severity.
  The CLI exits 2 for `--fail-on-warnings`, `--no-fail-on-warnings` and the
  config key `audit.failOnWarnings`. Use `--fail-on-findings`,
  `--no-fail-on-findings` and `audit.failOnFindings` respectively.
  Node rejects `failOnWarnings` and MCP rejects `fail_on_warnings` with
  an input error. Use `failOnFindings` in Node and `fail_on_findings` in MCP.
  JSON `policy_changes` records use the key `audit.failOnFindings`.
  Run `fallow migrate v4` to update scripts and config files. Use
  `--preserve-v3-defaults` to keep the v3 verdict for audit commands with
  `--fail-on-issues` or `--ci`.
  (Closes [#6785](https://github.com/fallow-rs/fallow/issues/6785))
