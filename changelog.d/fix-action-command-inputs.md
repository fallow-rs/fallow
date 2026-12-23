### Breaking

- **The GitHub Action and the GitLab template reject an input that the command does not use.** They ignored such an input, so a job passed although its gate, score or baseline did not run. The job now exits 2 before mutation testing and the analysis, and the Action stops in its first step. The error names each input and the commands that use it. Remove the input, or select one of those commands. A default value never causes this error. In GitLab, set the variable to `""` to drop a global value from one job.
  - `fail-on-regression`, `tolerance`, `regression-baseline` and `save-regression-baseline` need `dead-code`, `architecture` or a run without a command. The variables are `FALLOW_FAIL_ON_REGRESSION`, `FALLOW_TOLERANCE`, `FALLOW_REGRESSION_BASELINE` and `FALLOW_SAVE_REGRESSION_BASELINE`.
  - `only-analyses` and `skip-analyses` (`FALLOW_ONLY_ANALYSES`, `FALLOW_SKIP_ANALYSES`) need `audit` or a run without a command.
  - `gate` and `worsened` (`FALLOW_AUDIT_GATE`, `FALLOW_AUDIT_WORSENED`) need `audit`.
  - `security-gate` (`FALLOW_SECURITY_GATE`) needs `security`.
  - `runtime-coverage` (`FALLOW_PRODUCTION_COVERAGE`), `score`, `trend` and `save-snapshot` need `health`. `coverage` and `coverage-root` need `health` or `audit`. The GitLab template already rejected these inputs, except `FALLOW_PRODUCTION_COVERAGE`.

  (Closes [#7199](https://github.com/fallow-rs/fallow/issues/7199), [#7290](https://github.com/fallow-rs/fallow/issues/7290))
