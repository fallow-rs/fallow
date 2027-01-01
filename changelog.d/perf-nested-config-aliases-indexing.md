### Performance

- **Analysis time no longer grows with the square of the package count when
  packages inherit tsconfig `paths`.** In a monorepo where many packages extend
  one tsconfig with many `paths`, 4.2.0 compared each inherited path with all
  the others. It also did this for Nx projects that have only a `project.json`
  file. The plugin stage and the import resolver now use an index. Findings do
  not change. A generated Nx workspace with 400 packages and 200 paths takes
  about 0.1 seconds.
  (Closes [#8183](https://github.com/fallow-rs/fallow/issues/8183))
