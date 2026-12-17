### Fixed

- **Reuse the checked Vitest worker mode for parts of split wide mutants.**
  `fallow mutation` now looks up the worker check of a split part under the
  test-file set of its whole job instead of its narrower part slice, and counts
  the parts of one split mutant as one job for that set. Split parts now run in
  the reused or shared worker instead of falling back to isolated runs when
  `--concurrency` is above 1.
  Thanks [@emfelipe](https://github.com/emfelipe) for the report.
  (Closes [#6610](https://github.com/fallow-rs/fallow/issues/6610))
