### Fixed

- **The GitHub Action keeps the pull request scope when a combined run does not select `dead-code` or `architecture`.** A change of the Fallow config removed the automatic `--changed-since` when the job had a baseline. The Action now does this only when the run includes `dead-code` or `architecture`, because only these analyses read the dead-code baseline. Before, a job with `only-analyses: health` reported findings of the whole project. The Action reads the selection from `only-analyses`, `skip-analyses` and `args`. (Closes [#7327](https://github.com/fallow-rs/fallow/issues/7327))
