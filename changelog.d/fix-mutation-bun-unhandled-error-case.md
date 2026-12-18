### Fixed

- **`fallow mutation` gives correct results with Bun 1.5.** Bun 1.5 adds a failed test case to its JUnit report for an error outside a test, such as a test file that does not load. Fallow read it as an unknown test and lost the error. A mutant that such an error kills could then have the status `survived` or `runtime_error`.
