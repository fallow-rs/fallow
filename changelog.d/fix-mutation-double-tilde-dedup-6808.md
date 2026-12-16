### Fixed

- **`fallow mutation` counts the deletion of a tilde in `const n = ~~x` only once.**
  Both deletions produce `const n = ~x`. The remaining mutant keeps its ID.
  (Closes [#6808](https://github.com/fallow-rs/fallow/issues/6808))
