### Performance

- **Import resolution is faster in monorepos with many packages.** A failed bare import looks up the package that holds the importing file. The lookup now uses an index of the package roots instead of a scan of every package. The findings do not change.
  (Refs [#5624](https://github.com/fallow-rs/fallow/issues/5624))
