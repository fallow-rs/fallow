### Fixed

- **`fallow mutation` keeps `kill_matrix_complete` false when a staged timeout retries a subset of covering tests.** Under `--kill-matrix` with an explicit `--mutant-time-cap`, a staged mutant that times out early retries only the tests from the stages attempted so far. That retry and its split parts keep `kill_matrix_complete` false. Partial stage runs stay out of the outcome journal and the result cache. (Closes [#6147](https://github.com/fallow-rs/fallow/issues/6147))
