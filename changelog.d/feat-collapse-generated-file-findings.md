### Changed

- **Human and Markdown reports group dead code by generated file.**
  Each generated file has one row with its path and the count for each rule.
  Findings in handwritten files appear first. Use `--format json` for all
  details. The totals and exit codes stay the same.
