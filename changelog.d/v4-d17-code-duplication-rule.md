### Breaking

- **The GitHub Action and GitLab CI now use the same clone rule as the CLI.**
  `rules.code-duplication` defaults to `warn`. Set it to `error` to fail on
  any clone group. Set it to `off` to hide the groups and skip the duplication
  gates. Each group uses the highest severity of its files.
  (Closes [#6782](https://github.com/fallow-rs/fallow/issues/6782))
