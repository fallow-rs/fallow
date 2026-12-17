### Fixed

- **`fallow dead-code` no longer warns that Windows switches such as `start /D` are outside the project.** Package scripts still credit file arguments and warn about paths that leave the project.
  Thanks [@crystalfp](https://github.com/crystalfp) for the report.
  (Closes [#6734](https://github.com/fallow-rs/fallow/issues/6734))
