### Fixed

- **A project path that contains a package name no longer keeps that package in
  the type-aware warning.** In a session, the warning about packages outside the
  project kept a package that no file used anymore, when the path of the project
  contained its name, for example `react` in a directory `react-app`.
  (Closes [#8200](https://github.com/fallow-rs/fallow/issues/8200))
