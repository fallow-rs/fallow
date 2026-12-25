### Fixed

- **`fallow dead-code` finds a package whose name ends in `.css` in a plain CSS
  import.** `@import "normalize.css"` now credits the declared package when no
  file with that name is next to the stylesheet. Fallow reported an
  `unresolved-import` and an `unused-dependency`.
  (Closes [#7336](https://github.com/fallow-rs/fallow/issues/7336))
