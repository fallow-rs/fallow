### Changed

- **The `extract_complex_functions` refactoring target now names readability as the goal.** `fallow health --targets` said "Extract `<fn>` into smaller functions", while the `refactor-function` action of a complexity finding already asked for a function that is easier to read. Now the target says "Refactor `<fn>` ... to make it easier to read" and does not ask for a split. The function card of `fallow viz` also changes from "Split it into smaller functions" to "Make it easier to read". The category name `extract_complex_functions` and the JSON shape do not change. Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the patch.
  (Closes [#5734](https://github.com/fallow-rs/fallow/issues/5734))
