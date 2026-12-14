### Fixed

- **Extract Angular template pipe expressions nested inside parentheses and brackets.**
  `fallow-extract` extracts pipe names, inputs, and arguments from groups such as `(value | date: defaultDateFormat()) ?? ''`.
  It also extracts pipes inside pipe arguments and comma-separated lists.
  `unused-protected-class-members` and `unused-class-members` now credit referenced Angular component members in those expressions.
  `CACHE_VERSION` increases from 544 to 545 because Angular template extraction records more member facts.
  (Closes [#6398](https://github.com/fallow-rs/fallow/issues/6398))
