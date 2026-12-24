### Fixed

- **`fallow security` says how many matches it leaves out.** The default report keeps matches with source evidence, four categories that need none, and the rules in `security.candidates`. It removed the other matches without a message, so a report with 0 items looked like clean code. The human report, the `--summary` report and the GitHub job summary now print the number and name `--candidates`. The JSON has the new field `matches_without_source_evidence`.
