### Fixed

- **The `Fallow` check run no longer reports success when a gate fails without a finding or an audit checks no change.** Both check runs are now `neutral`. The titles are `Quality gate failed` and `No change checked`. GitHub accepts `neutral` for a required check, so make the workflow job the required check to block a merge.
  (Closes [#7451](https://github.com/fallow-rs/fallow/issues/7451))
