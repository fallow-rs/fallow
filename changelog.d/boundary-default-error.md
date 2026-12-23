### Changed

- **The boundary rules default to `error` again, as in version 3.** `boundary-violation`, `boundary-coverage` and `boundary-call-violation` had the default `warn` in 4.0.0-rc.1, so `fallow architecture`, `fallow audit` and a run without a command passed on a violation of the declared boundaries. These rules report only what `boundaries` in the config forbids. The editor shows them with the severity from the config, not always as a warning. To keep a warning, set the rule to `warn`. (Closes [#7384](https://github.com/fallow-rs/fallow/issues/7384))
