### Fixed

- **Combined SARIF has a duplication run when the project has no duplication findings.** The bare `fallow --format sarif`, `--sarif-file` and `fallow report --from` now give a `fallow/duplication/` run with `results: []`. Before, the document had no duplication run when another analysis also ran, so GitHub code scanning had no upload that closes the old duplication alerts. A run that skips the duplication analysis still gives no duplication run.
  (Closes [#7411](https://github.com/fallow-rs/fallow/issues/7411))
