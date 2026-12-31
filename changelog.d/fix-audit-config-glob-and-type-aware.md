### Fixed

- **`fallow audit` now reports findings introduced by code-config glob/workspace changes and type-aware config edits.** Changes to files matched by `ctx.fs.glob` (including docs) or workspace renames now trigger the base config comparison, and `--type-aware` audits compare type-aware findings such as `constant-parameter` against the base config. (Closes [#7982](https://github.com/fallow-rs/fallow/issues/7982))
