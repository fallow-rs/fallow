### Added

- **`fallow dead-code` can report keys that no caller reads on a returned object.** Set `rules.unused-return-key` to `warn` or `error` to enable this check.
  Fallow must see all callers and a read of another key.
  Check the value for side effects before you remove a key.
  The first run rebuilds the parse cache to record the keys and their reads.
  Fallow also rebuilds the duplication cache because the rule changes the indexes of stored suppressions.
  (Closes [#7771](https://github.com/fallow-rs/fallow/issues/7771))
