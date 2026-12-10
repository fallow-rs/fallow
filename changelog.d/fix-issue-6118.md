### Fixed

- **`fallow mutation` no longer writes a capped static mutant to the outcome journal as `survived`.** When a static mutant reaches `--mutant-time-cap` before all covering tests run, the scheduler now settles its status to `pending` before the worker returns the attempt. The outcome journal skips the mutant, `--resume` runs it again instead of replaying a survivor into the report or result cache, and the retry reserve no longer counts capped mutants as retries. (Closes [#6118](https://github.com/fallow-rs/fallow/issues/6118))
