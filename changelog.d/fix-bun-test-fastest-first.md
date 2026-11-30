### Fixed

- **`fallow mutation` with `bun test` or `node:test` runs the test files in the order of the request.** The scheduler sends the covering tests of a mutant in a set order: first the tests that killed other mutants, then the fastest tests. The runner then started the test files in name order. A slow test file with a name that sorts first ran to completion before the fast file that kills the mutant. The runner now starts the test files in the order of the request. A mutant at module level, which each test file that loads the module covers, gets the largest gain. When more than one test file kills a mutant, `killed_by` can name another file than in an earlier version.
  (Closes [#5315](https://github.com/fallow-rs/fallow/issues/5315))
  Thanks [@yamatakeru](https://github.com/yamatakeru) for the report.
