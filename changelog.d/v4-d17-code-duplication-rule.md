### Breaking

- **The GitHub Action and GitLab template no longer fail on clone groups by default.**
  `rules.code-duplication` defaults to `warn`. Set it to `error` to fail on
  any clone group. Set it to `off` to hide the findings and skip the duplication
  gates. Each group uses the highest severity of its files.
  The `duplication` JSON report always includes `gate_outcomes` with
  `duplication-findings`. Its `observed` value counts groups at `error`.
  Earlier versions counted all groups. Editor diagnostics for clone groups
  change from information to warnings or errors. SARIF results for clone
  groups at `error` use the `error` level.
  (Closes [#6782](https://github.com/fallow-rs/fallow/issues/6782))
