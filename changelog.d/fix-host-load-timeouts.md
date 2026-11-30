### Fixed

- **`fallow mutation` gives fewer `timeout` verdicts that come from host load.** A loop timeout of a run with bail stopped the other covering tests, and a test of another file that kills the mutant did not run. The runner can order the test files differently from run to run, so the same mutant was `killed` on one run and `timeout` on the next. After a loop timeout, Fallow now runs the tests that did not run, and a kill of that run makes the mutant `killed`. A timeout from the watchdog also got no retry when a new companion took over the tests and its control run was fast. That timeout now keeps the doubled retry.
  (Closes [#5528](https://github.com/fallow-rs/fallow/issues/5528))
