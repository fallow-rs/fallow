### Fixed

- **`fallow audit` counts literal rows in parameterized tests.** `weakened-test` counts each row in literal `it.each`, `test.each`, `it.for`, and `test.for` tables. Converting separate tests into a literal table preserves the test and assertion counts, and removing a literal row reports a drop. When any changed test file has an uncountable parameterized or loop-registered test, both sides fall back to declaration-based counts. (Closes [#7802](https://github.com/fallow-rs/fallow/issues/7802))
