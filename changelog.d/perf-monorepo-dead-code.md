### Performance

- **`fallow dead-code` is about 2.8 times faster on monorepos with many workspaces.** Plugin detection now runs beside the parse, and it reads the config and manifest files of the workspaces in parallel. A probe of a file that does not exist costs one `stat` call. Together with the other changes for #5624, the analyze, entry point and import resolution stages also do less work for each workspace. On a public monorepo with 205 workspaces and 2,813 source files, a cold run fell from 1.61 s to 0.58 s (release build, median of 9 runs on Apple Silicon). The findings do not change, and single-package projects do not get slower.
  (Closes [#5624](https://github.com/fallow-rs/fallow/issues/5624))
