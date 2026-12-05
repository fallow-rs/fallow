### Performance

- **File discovery no longer copies the compiled ignore globs.** The ignore set of `ignorePatterns`, the `ignoreFindings` matcher and the `ignoreDependencies` matcher now share their compiled glob sets between clones. Since globset 0.4.22, a copy of a glob set copies every glob, so each discovery and each clone of the resolved config paid this cost. The output does not change. (Closes [#5839](https://github.com/fallow-rs/fallow/issues/5839))
