### Fixed

- **A mutant that two different tests detect is no longer `flaky` on a host
  under load.** A kill by an error, not by an assertion failure, must repeat in
  a second run when the host is under load. When another test failed first in the
  second run, `fallow mutation` gave the status `flaky`, and the mutant left the
  score. An assertion failure of another test now confirms the kill. For an error
  of another test, the mutant runs one more time with these two tests and the
  earlier tests of their files. It is `killed` when one of the two tests fails
  again. Two unrelated transient errors stay `flaky`.
  (Closes [#7301](https://github.com/fallow-rs/fallow/issues/7301))
