### Added

- **An `entry`, `supportEntry` or `dynamicallyLoaded` pattern that matches no file now gives a note.**
  Before, a typo such as `scripts/biuld.ts` or a pattern for a deleted file gave no sign.
  Human output prints one note per setting, for example `Note: entry pattern matched no file this run: scripts/biuld.ts`.
  JSON has an `entry-pattern-unmatched`, `support-entry-pattern-unmatched` or `dynamically-loaded-pattern-unmatched` entry in `workspace_diagnostics`.
  SARIF, Markdown and the editor show the same entries.
  A pattern with a `!` prefix gets its own hint, because these lists do not support exclusions.
  The exit code does not change, and a `--production` run reports none of these patterns.
  (Closes [#8147](https://github.com/fallow-rs/fallow/issues/8147))
