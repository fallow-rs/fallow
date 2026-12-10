### Fixed

- **No authored text stays on disk after a signal stops `fallow mutation --mutants`.** Before, a SIGINT during the mutant runs left the run directory, and its instrumented copy held the `replace` text of each authored edit. Now the signal cleanup removes the directory after the companions end. After a `SIGKILL`, the next `fallow mutation` run removes it. `fallow mutation laws` also removes the run directory of its challenge entries, which before stayed also after a normal end. ([#6109](https://github.com/fallow-rs/fallow/issues/6109))
