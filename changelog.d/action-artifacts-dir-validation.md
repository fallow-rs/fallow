### Fixed

- **The GitHub Action rejects more `artifacts-dir` values outside the workspace.** The Action now exits with code 2 for a `..` segment or a leading slash written with backslashes. It also rejects a Windows drive path such as `C:\reports` and a value with a control character such as a tab. Before, the Action accepted these values. A relative path with backslashes, such as `reports\fallow`, stays valid. ([#8192](https://github.com/fallow-rs/fallow/pull/8192))
