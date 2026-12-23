### Fixed

- **The preset of `conventional-changelog -p` is no longer an unused dependency.** The command `conventional-changelog -p angular` loads the package `conventional-changelog-angular`. Fallow now credits the package that `-p` or `--preset` names, also for `conventional-recommended-bump`. (Closes [#7381](https://github.com/fallow-rs/fallow/issues/7381))
