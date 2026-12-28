### Fixed

- **Concurrent security gates reuse the base cache of each project.**
  A preset edit in another project no longer causes a new base run.
  Fallow still checks the presets that each project uses.
  (Closes [#7869](https://github.com/fallow-rs/fallow/issues/7869))
