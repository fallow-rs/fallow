### Fixed

- **Import aliases of `jsconfig.json` resolve.** Fallow now reads `paths`,
  `baseUrl` and `rootDirs` from `jsconfig.json`. Before, each aliased import
  gave a false `unresolved-import`, and the file behind it gave a false
  `unused-file`. When a directory has both files, `tsconfig.json` has priority.
  (Closes [#7373](https://github.com/fallow-rs/fallow/issues/7373))
