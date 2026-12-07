### Fixed

- **Duplication detection now hashes regular expression patterns and flags.** Before, every regular expression literal produced the same token hash. Two functions that differed only in a regex pattern or flag set matched as clones. Regular expression tokens now store canonical `/pattern/flags` text. Flags sort in alphabetical order, and values stay distinct across `strict`, `mild`, `weak`, and `semantic` modes. Clone groups that contain regular expressions get updated `dup:` fingerprints, so refresh affected baselines (`--save-baseline`) and `duplicates.ignoredClones` keys. The token cache format changed, so the first run after the upgrade tokenizes files again (`DUPES_CACHE_VERSION` 34). (Refs [#5956](https://github.com/fallow-rs/fallow/issues/5956))

### Performance

- **Duplication file filtering now memoizes parent-directory symlink checks.** With `duplicates.ignoreSymlinks` enabled, file filtering caches ancestor directory states in a shared `SymlinkMemo`. Each shared parent directory gets one `lstat` call instead of one per path component per file. Report annotation skips redundant re-checks on surviving files when `ignoreSymlinks` is enabled. (Refs [#5956](https://github.com/fallow-rs/fallow/issues/5956))
