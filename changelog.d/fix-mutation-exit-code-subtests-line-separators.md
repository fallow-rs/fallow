### Fixed

- **A mutation report states the exit code of a run that a signal stopped.** The
  JSON report of such a `fallow mutation` run had `exit_code` 0 or 1. When the
  command cannot write its `--output-file`, the saved report also had the wrong
  code. The report now has the exit code of the process. The report of the
  signed mutation extension follows the same rule, also for `verify-tests`. A
  signal that arrives while the command writes its finished report no longer
  changes the exit code.
  (Closes [#7246](https://github.com/fallow-rs/fallow/issues/7246))
- **`fallow mutation` runs `node:test` subtests whose parent test is not in the
  run.** `node:test` runs a subtest only when its parent test also matches the
  name filter. When one subtest failed without a mutant, the run stopped with
  `FALLOW_MUTATION_RUNNER_FAILED`, or a mutant became `runtime_error`. On a host
  under load, a killed mutant could also become `runtime_error`. The
  run now selects the parent tests too, and a failure of a test that it did
  not request no longer stops it.
  (Closes [#7221](https://github.com/fallow-rs/fallow/issues/7221))
- **One transient error no longer turns a survivor into a killed mutant.** On a
  host under load, an error such as a port that is not free could fail one test
  in the retry of a survivor or of a timeout. The mutant then became `killed`. The kill must now
  repeat in one more run with the mutant. Otherwise the mutant is `flaky`.
- **A Unicode line separator in a test name or a file path no longer stops a
  run.** U+2028 and U+2029 are legal in JSON strings, but the mutation companion
  read them as line breaks. The run then stopped with `the request line is not
  valid JSON`. The session of the type-aware sidecar had the same defect.
  (Closes [#6868](https://github.com/fallow-rs/fallow/issues/6868))
