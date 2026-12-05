### Performance

- **File discovery no longer copies compiled glob sets.** Since globset 0.4.22, a copy of a glob set copies every glob. Each discovery copied the file-type globs of the walk, and each clone of the resolved config copied the ignore globs. Discovery now reads the file-type globs by reference. The `ignorePatterns`, `ignoreFindings` and `ignoreDependencies` matchers share their compiled globs between clones. The output does not change. (Closes [#5839](https://github.com/fallow-rs/fallow/issues/5839))
