### Fixed

- **`fallow dead-code` now selects a stable owner when installed packages share a command.**
  Fallow prefers the package that the installed link or pnpm shim identifies.
  If neither identifies a candidate, Fallow uses the lexicographically first package name.
  (Closes [#6966](https://github.com/fallow-rs/fallow/issues/6966))
