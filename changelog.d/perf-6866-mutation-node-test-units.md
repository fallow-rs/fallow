### Performance

- **`fallow mutation` starts fewer Node processes on `node:test` projects.**
  The first run of a mutant can put its test files in one process, and the next
  process starts before its mutant is known. A survivor with many test files
  gains the most. On one public project with 40 test files, the first run of a
  survivor with more than 10 test files took 0.9 s instead of 8.3 s on a busy
  host. A project where most mutants die in the first test file gains little.
  The retry of a survivor still runs each test file in its own process, and
  that retry decides the result. This needs Node.js 24.23 or a later 24
  release, or Node.js 26.12 or a later 26 release. Other versions, and test
  scripts with `--require`, `--import` or a loader flag, run as before.
  (Closes [#6866](https://github.com/fallow-rs/fallow/issues/6866))
