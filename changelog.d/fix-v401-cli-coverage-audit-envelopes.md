### Fixed

- **A review envelope states the exit code of its run.** The `review-github`
  and `review-gitlab` formats wrote `exit_code: 0` when a gate failed and the
  process exited 1. The envelope now has the same `exit_code` as the JSON
  report. `fallow report --from` keeps the code of the saved run. It refuses a
  saved report with an invalid `exit_code`.
  (Closes [#7191](https://github.com/fallow-rs/fallow/issues/7191))
- **`fallow coverage setup --format json` prints the JSON report.** The command
  accepted the format and printed text. It now prints the same report as
  `--json`, also with `--cloud` and with `FALLOW_FORMAT=json`. Invalid input for
  `--cloud` now gives a JSON error on stdout when the format is JSON.
  (Closes [#7190](https://github.com/fallow-rs/fallow/issues/7190))
- **The coverage inventory has the same functions as the production data.**
  `fallow coverage upload-inventory`, `coverage analyze` and `inspect` now use
  the rules of the coverage instrumenter. The inventory omits a `#private`
  method or accessor and a function behind an ignore directive. They no longer
  shift the later `(anonymous_N)` names. The callback of `foo?.(cb)` has the name `foo`.
  (Closes [#7162](https://github.com/fallow-rs/fallow/issues/7162))
