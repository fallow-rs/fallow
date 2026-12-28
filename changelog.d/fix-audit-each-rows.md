### Fixed

- `fallow audit` counts each row in literal `it.each`, `test.each`, `it.for` and `test.for` tables. Converting tests to a table preserves the count, and removing a row can trigger `weakened-test` (#7802).
