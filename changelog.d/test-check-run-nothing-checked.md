### Fixed

- **The `Fallow` check run no longer reports success when a gate fails without a finding or an audit checks no change.** These check runs are now `neutral`, with the title `Quality gate failed` or `No change checked`. A run that exits non-zero without a failed gate, for example because it cannot judge a baseline, is `neutral` with the title `Quality gate not complete`. GitHub accepts `neutral` for a required check, so make the workflow job the required check to block a merge.
  (Closes [#7451](https://github.com/fallow-rs/fallow/issues/7451))
