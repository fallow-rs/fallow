### Performance

- **The analyze stage of `fallow dead-code` is faster in monorepos with many workspaces.** Several steps tested each file or import against each workspace root. Now they test the cheap condition first, such as the file name or the import specifier, and the JSX runtime credits and the public-package hints run in parallel. The findings do not change.
  (Refs [#5624](https://github.com/fallow-rs/fallow/issues/5624))
