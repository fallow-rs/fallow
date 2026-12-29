### Fixed

- **`fallow audit` detects removed rows in literal `describe.each`, `describe.for`, `suite.each`, and `suite.for` tables.** Each row counts the tests and assertions inside the suite, including nested tables. When any changed test file has an uncountable suite table, a non-inline suite callback, or helper-registered tests, both sides fall back to declaration-based counts. (Closes [#7873](https://github.com/fallow-rs/fallow/issues/7873))
