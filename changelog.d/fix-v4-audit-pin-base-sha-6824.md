### Fixed

- **`fallow audit` keeps in-memory base snapshots tied to the commit it read.**
  If the base branch moves during an audit, Fallow no longer caches the old
  files under the new commit. (Closes [#6824](https://github.com/fallow-rs/fallow/issues/6824))
