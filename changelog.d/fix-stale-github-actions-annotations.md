### Fixed

- **The GitHub Action omits check-run annotations when `annotations: false` or `review-comments: true` is set.** Before this fix, `Post check run` attached inline annotations to the `Fallow` check run when the workflow annotations step did not run. That ignored `annotations: false`, duplicated review comments, and left stale check-run annotations unless you set `check-run: false`. The `Fallow` check run now keeps its conclusion, summary, and gate rows without inline annotations in both modes. (Refs [#6941](https://github.com/fallow-rs/fallow/issues/6941))
