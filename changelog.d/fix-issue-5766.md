### Changed

- **The output schema now gives the empty change set rule for each `fallow audit` section.** When `changed_files_count` is 0, the audit runs no analysis and omits `dead_code`, `duplication` and `complexity`. Before, only `dead_code` gave this rule, so a consumer could read an absent `duplication` or `complexity` section as a missing analysis.
  The `changed_files_count` text now names the rule, and each section text names its `summary.*_skipped` flag. The `fallow review --brief` schema gives the same rule. The JSON output does not change. (Closes [#5766](https://github.com/fallow-rs/fallow/issues/5766))
