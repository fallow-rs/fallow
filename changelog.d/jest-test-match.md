### Fixed

- **`fallow dead-code` recognises more tests selected by Jest.**
  Fallow resolves `<rootDir>` in `testMatch`, including package scripts that
  set `--rootDir`, and understands grouped patterns such as `*.(spec|test).ts`.
  (Closes [#7470](https://github.com/fallow-rs/fallow/issues/7470))
