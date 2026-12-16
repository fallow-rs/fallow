### Fixed

- **Fallow recognizes Nitro v3 projects that depend on `nitro`.** The Nitro
  plugin credits routes and config files for both `nitro` and `nitropack`.
  It keeps production dependency warnings active when `nitro start` or
  `nitro serve` runs the server from source.
  (Closes [#6749](https://github.com/fallow-rs/fallow/issues/6749))
