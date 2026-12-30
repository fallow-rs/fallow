### Changed

- **`fallow mutation` leaves out more mutants that no test can kill.** For `name.length > 0`, the mutant `name.length != 0` gives the same result, because a length is never negative.
  Fallow already left out this mutant for a known array. It now also does this for strings, for the `size` of a `Map` or a `Set`, and for results such as `Object.keys(value)`, `items.filter(...)` and `name.trim()`.
  `fallow mutation --plan --skipped` lists these mutants with the reason `proven-comparison`. The ids of the other mutants do not change.
