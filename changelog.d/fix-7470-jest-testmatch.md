### Fixed

- **Jest `testMatch` globs expand `<rootDir>` and extglob groups.** Fallow now
  resolves `<rootDir>` (including `--rootDir` overrides in `package.json`
  scripts), splits top-level `|` alternations, and rewrites bare and extglob
  groups in Jest `testMatch` patterns so matched test files are not reported as
  unused.
  (Closes [#7470](https://github.com/fallow-rs/fallow/issues/7470))
