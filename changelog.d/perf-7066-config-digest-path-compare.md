### Performance

- **Fallow sorts file paths faster.** The paths of one project share a long
  root. On Linux and macOS, Fallow now finds the first difference between two
  paths eight bytes at a time. The digest of the configuration also needs fewer
  copies. The order of reports and the cache identity do not change.
  (Refs [#7066](https://github.com/fallow-rs/fallow/issues/7066))
