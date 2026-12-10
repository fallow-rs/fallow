### Fixed

- **A signal during the mutant runs of `fallow mutation` now prints the partial report.** The docs promised the report of the finished mutants, but the process ended before the report in most runs, and a printed report showed the stopped mutants as `runtime_error`. Now the signal handler waits for the report after it ends the companions. Each mutant whose run did not end before the signal is `pending`, and the completion has the new reason `interrupted`. A second signal ends the run at once. ([#6110](https://github.com/fallow-rs/fallow/issues/6110))
