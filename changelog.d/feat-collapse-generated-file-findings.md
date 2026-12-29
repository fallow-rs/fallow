### Changed

- **Human and Markdown reports group dead code by generated file.**
  Each row shows the path and the count for each rule. Handwritten code
  appears first. Use `--file` or `--finding-id` to see individual locations.
  JSON, totals, and exit codes stay the same. Fallow rebuilds the parse
  cache once to store `DO NOT EDIT` directives for reports.
