### Added

- **`fallow mutation export --export-format html` writes a mutation report as one HTML page.**
  The page opens offline: it has no script and sends no request.
  It shows the score with and without uncovered mutants, the formula of each score, the count for each status, and each changed line per file.
  A partial run shows its reasons above the scores.
  Use `-o report.html` to write the page to a file. The default export stays JSON.
  (Closes [#6813](https://github.com/fallow-rs/fallow/issues/6813))
