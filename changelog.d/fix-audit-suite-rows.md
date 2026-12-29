### Fixed

- **`fallow audit` detects removed rows in literal `describe.each` and `describe.for` tables.** Each row counts the tests and assertions inside the suite, including nested tables.
  (Closes [#7873](https://github.com/fallow-rs/fallow/issues/7873))
