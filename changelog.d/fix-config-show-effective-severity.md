### Fixed

- **`fallow config show --resolved` gives the severity that a run uses for each rule.** Type-aware analysis and production mode change the severity of some rules, and `fallow config show` did not say that. Two configs could give the same output while one run failed. The new `rules` object has the severity of the run, the configured severity and the reason for a difference. `fallow config show` keeps its JSON and prints a note on stderr when the config causes a difference. (Closes [#7484](https://github.com/fallow-rs/fallow/issues/7484))
