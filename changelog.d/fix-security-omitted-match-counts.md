### Fixed

- **`fallow security` shows how many matches it omitted for lack of source evidence.** The human report, Markdown summaries and VS Code now tell you how to include those matches with `--candidates`. JSON reports include `matches_without_source_evidence` at the top level or under `summary` with `--summary`. When the scan only omits matches, Fallow posts a PR comment and reports a neutral status.
