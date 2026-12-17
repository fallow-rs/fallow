### Breaking

- Unused shared options now exit 2 on `fallow security`, `fallow project info`, `fallow inspect` and `fallow dead-code --impact-closure`. For example, use `project info --base` only with `--entry-weight` or `--affected-tests`. Run baseline growth gates separately from impact traces. `fallow duplication` also rejects type-aware options. The GitHub Action and GitLab template skip type-aware settings for security and duplication. Run `fallow migrate v4` to preview script changes.
