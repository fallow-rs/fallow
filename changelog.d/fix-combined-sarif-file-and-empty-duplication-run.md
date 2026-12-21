### Fixed

- **Combined `--sarif-file` now includes duplication and health runs.** Bare `fallow --sarif-file <path>` writes the same categorized multi-run SARIF document as `fallow --format sarif` and `fallow report --format sarif`, before recording the `--sarif-file` request outcome.
- **Clean duplication-only combined SARIF emits one empty run.** Running `fallow --only-analyses duplication --format sarif` (or replaying its saved JSON with `fallow report --format sarif`) on a project with zero duplicates now emits a `fallow/duplication/` run with `results: []` instead of `runs: []`, and the GitHub Action rejects SARIF files with empty `runs`.
