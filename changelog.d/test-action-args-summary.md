### Fixed

- **The GitHub Action and the GitLab template name the problem when the extra arguments contain `--summary`.** The job exits 2 before the analysis and tells you to remove the flag. Before, the analysis ran, and a later step failed with `saved dead-code report requires a findings array`.
  (Closes [#7413](https://github.com/fallow-rs/fallow/issues/7413))
- **A job with a monorepo root no longer prints a false diff warning.** The step that posts the comment said that it could not place the diff and reported every finding. The comment had the correct scope.
  (Closes [#7414](https://github.com/fallow-rs/fallow/issues/7414))
