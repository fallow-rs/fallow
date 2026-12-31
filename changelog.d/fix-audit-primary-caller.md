### Fixed

- **`fallow audit <path>` points to a caller inside the requested path.**
  For an unlisted dependency or binary with several callers, the report
  prefers a changed file in scope and keeps the full list of callers.
  (Closes [#8145](https://github.com/fallow-rs/fallow/issues/8145))
