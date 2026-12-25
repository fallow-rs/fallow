### Fixed

- **`fallow report --from` now preserves `--group-by` groups for saved bare combined reports in Markdown.** Bare `fallow --group-by <mode> --format json` now records `grouped_by` on the combined JSON envelope, and saved combined Markdown rendering applies the resolved grouping to the dead-code section. (Closes [#7481](https://github.com/fallow-rs/fallow/issues/7481))
