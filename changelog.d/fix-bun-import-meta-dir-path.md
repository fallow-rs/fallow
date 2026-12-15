### Fixed

- **Fallow credits files referenced through Bun `import.meta.dir` and `import.meta.path`.**
  Directory-anchor paths (`path.join`, `path.resolve`, Alchemy configs, plugin config anchors, and trusted-path checks) now accept `import.meta.dir` alongside `import.meta.dirname`.
  Module-file paths (`path.dirname`, `child_process.fork` `path.resolve`, `createRequire`, and trusted-path checks) now accept `import.meta.path` alongside `import.meta.filename`.
  Fallow rebuilds the parse cache and the graph cache once after the upgrade.
  (Closes [#6636](https://github.com/fallow-rs/fallow/issues/6636))
