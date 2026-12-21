### Fixed

- **Failed commands no longer truncate `--output-file`.** When a command fails before it renders a report, Fallow discards the staged file. Existing report files keep their content, and Fallow does not create empty files for missing paths. Commands that render a report and fail a findings gate still write the report.
