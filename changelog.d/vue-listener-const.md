### Fixed

- **Vue’s `absent-component-listener` now recognizes local string constants in `$on` and `$once`.** Passing a constant initialized with a string literal keeps findings for unrelated events visible. (Closes [#8197](https://github.com/fallow-rs/fallow/issues/8197))
