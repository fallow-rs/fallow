### Changed

- **The action documentation states when GitHub hides an old annotation.** GitHub keeps the annotations of an earlier workflow run on the same commit, and the action cannot delete them. Set `review-comments: true` to keep the inline findings equal to the latest run. (Refs [#6941](https://github.com/fallow-rs/fallow/issues/6941))
