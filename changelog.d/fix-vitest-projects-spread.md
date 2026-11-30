### Fixed

- **`fallow dead-code` no longer reports the setup file or the test files of a Vitest project behind a spread in `test.projects`.** A config can add a project with `...(flag === false ? [] : [defineProject(project)])`. Fallow now reads a spread of an array literal in a config array, and each array literal branch of a conditional spread. This also covers `include`, `setupFiles` and `globalSetup` lists, and the arrays of other tool configs.
  (Closes [#5566](https://github.com/fallow-rs/fallow/issues/5566))
