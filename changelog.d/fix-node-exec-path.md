### Fixed

- **Fallow follows scripts launched with `spawn(process.execPath, args)`.** It also recognizes module-level constant arrow functions that pass the program and arguments straight through to a process API.
  (Closes [#7991](https://github.com/fallow-rs/fallow/issues/7991))
