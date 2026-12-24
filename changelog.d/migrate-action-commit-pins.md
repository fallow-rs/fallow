### Fixed

- **`fallow migrate v4` migrates an Action step that is pinned to a commit.** Each commit counted as older than 3.59, so the step did not change and some notes were missing. The migration now reads the version from a comment such as `# v3.59.1` after the commit SHA. Without a version comment it does not change the step, but it prints all notes for the step. (Closes [#7519](https://github.com/fallow-rs/fallow/issues/7519))
