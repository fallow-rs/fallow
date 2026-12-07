### Fixed

- **Fallow now recognizes suppression markers in preserved `/*!` comments.** Before, the parser read `!` after `/*` as comment text, so markers on the `/*!` line had no effect. Now, Fallow strips one `!` directly after `/*` in both the JS/TS parser and the line scan. All `fallow-ignore-*` and `fallow-override-threshold-next-line` markers work in single-line and multi-line `/*!` comments, and `fallow suppressions` lists them.
  (Closes [#5954](https://github.com/fallow-rs/fallow/issues/5954))
  Thanks [@cr101](https://github.com/cr101) for the report.
