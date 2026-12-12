### Fixed

- **Resolve Vitest `test.dir` against the directory that Vitest runs in.** Vitest uses `test.dir` as it is, so a relative `dir` is relative to the directory that Vitest runs in, also when the config sets `test.root`. The Vitest plugin resolved `test.dir` below `test.root`. For a config with both values, Fallow reported the test files below `test.dir` as unused.
