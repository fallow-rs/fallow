### Fixed

- **`constant-parameter` now reports `unused-default` for defined literal and object literal arguments.** Previously, calling a defaulted identifier parameter with distinct defined literals (such as `false` and `true`) or with object literals missed `unused-default` in both syntactic and `--type-aware` modes. (Closes [#7901](https://github.com/fallow-rs/fallow/issues/7901))
