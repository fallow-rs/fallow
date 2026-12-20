### Breaking

- **Bare `fallow` exits 1 when an enforced gate fails in any output format.**
  For jobs that only publish a report, use `fallow --format json --report-only`
  or `fallow --format sarif --report-only`. Keep `--fail-on-issues` or `--ci`
  to promote warnings and fail on any clone group.
  (Closes [#3874](https://github.com/fallow-rs/fallow/issues/3874))
- **An incomplete required comparison exits 2, even with `--report-only`.**
  Fetch the base history for an audit or a changed-file check. Use the same
  scope for a baseline gate and its saved counts. A valid empty diff passes.
  (Closes [#6400](https://github.com/fallow-rs/fallow/issues/6400))
