### Fixed

- **The GitHub Action keeps the pull request scope when a combined run does not select `dead-code` or `architecture`.** A change of the Fallow config removed the automatic `--changed-since` when the job had a dead-code baseline. The Action did this also when `only-analyses` or `skip-analyses` excluded the analyses that read this baseline, so the job reported findings of the whole project. The Action now reads the selection from the two inputs and from `args`. (Closes [#7327](https://github.com/fallow-rs/fallow/issues/7327))
