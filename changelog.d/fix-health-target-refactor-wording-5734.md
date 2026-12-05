### Changed

- **The `extract_complex_functions` refactoring target now names readability as the goal.** `fallow health --targets` said "Extract `<fn>` into smaller functions", while the `refactor-function` action of a complexity finding already asked for a function that is easier to read. Both surfaces now give the same advice and do not ask for a split. The category name `extract_complex_functions` and the JSON shape do not change.
  (Refs [#5734](https://github.com/fallow-rs/fallow/issues/5734))
