### Fixed

- **`fallow fix` refuses conflicting rewrites.** It stops before writing if a
  whole-file rewrite and source edits target the same file. It also skips an
  entire group of edits when a blank-line deletion hides an overlap.
  (Ref [#6826](https://github.com/fallow-rs/fallow/issues/6826))
