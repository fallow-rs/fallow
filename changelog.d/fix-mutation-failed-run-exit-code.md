### Fixed

- **A failed `fallow mutation` run no longer passes the CI job.** When the test
  suite fails before the first mutant, `fallow mutation` exits 2. The JSON
  report had `exit_code: 0`, and the mutation step of the GitHub Action and of
  the GitLab template used that value, so the job passed. The report now has
  the exit code of the failed run. The step also no longer uses an exit code
  from the report that is lower than the exit code of the process.
  (Refs [#7246](https://github.com/fallow-rs/fallow/issues/7246).)
