### Fixed

- **The GitHub Action no longer overwrites fresh reports on repeated invocations in one job.** Later steps for the same project root reuse the first analysis cache restore instead of extracting the cache again. When `artifacts-dir` is inside `<root>/.fallow`, the Action logs a warning advising you to move it outside `.fallow`. (Closes [#7895](https://github.com/fallow-rs/fallow/issues/7895))
