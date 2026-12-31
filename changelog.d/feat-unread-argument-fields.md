### Added

- **The new rule `unused-argument-key` reports object argument fields that a function never reads.** When `describe({ id, source })` reads only `input.id`, callers build `source` for nothing, and tests can assert a value that has no effect. The finding names the property in the parameter type and lists the fields at the calls.
  The rule is off by default. Set `"unused-argument-key": "warn"` in `rules`, or run `fallow dead-code --only-rules unused-argument-key`.
  Fallow reports a key only when it sees each caller and each use of the parameter. It skips exported types, shared types, spreads, computed keys and parameters that the function passes on.
  Check the value of a field for side effects before you remove it. No automatic fix exists.
  (Closes [#7909](https://github.com/fallow-rs/fallow/issues/7909))
