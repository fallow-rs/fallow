### Performance

- **Plugin entry points compile faster in monorepos with many workspaces.** A plugin entry rule now compiles its regex on its first match, because most rules never meet a candidate file. Each glob is parsed once, and the glob sets of the workspaces compile in parallel. The entry points do not change.
  (Refs [#5624](https://github.com/fallow-rs/fallow/issues/5624))
