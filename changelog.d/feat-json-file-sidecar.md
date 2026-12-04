### Added

- **The new global option `--json-file <PATH>` writes the JSON report to a file, while stdout keeps the output of `--format`.** A CI job can now print a `human` or `compact` report to the job log and keep the full JSON report as an artifact, or as the input of `fallow report --from`, from one run. The option works with bare `fallow`, `dead-code`, `architecture`, `dupes`, `health`, `audit` (also with `--brief`) and `security`. Other commands exit with code 2.
  - The file holds the full JSON report of the command line. `--pretty` indents it. `--lean` and `--summary` change stdout only, so the file is always a full report that `fallow report --from` accepts.
  - In a bare run with human output, the `gate_outcomes` of the file mark the findings gates as enforced, because that run exits 1 on findings also without `--fail-on-issues`.
  - The path must resolve inside the project root, its Git work tree, the CI workspace or a temp directory. It must not name the same file as `--output-file`, `--sarif-file` or an input of the run, such as `--baseline`.
  - A trace option replaces the report, so it cannot be used with `--json-file`.
  - Fallow creates the file empty before the analysis. When the file cannot be written, the run exits with code 2, and the error is on stderr.
  (Closes [#5764](https://github.com/fallow-rs/fallow/issues/5764))

### Fixed

- **`--output-file` no longer erases an input of the run.** Fallow opens the file of `--output-file` before the analysis. When it named the same file as `--config`, `--diff-file`, `--churn-file`, `--baseline`, `--regression-baseline`, `--coverage`, `--dupes-baseline` or `--health-baseline`, the input was empty when the analysis read it. The run now exits with code 2 and names both options.
