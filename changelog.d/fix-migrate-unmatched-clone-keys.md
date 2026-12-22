### Fixed

- **`fallow migrate v4` no longer stops at a clone key or a baseline entry that it cannot convert.** One `duplicates.ignoredClones` key without a clone group stopped the complete migration with exit code 2. Keys with a numeric suffix, such as `dup:6f12ab341234abcd-2:2`, had the same effect. The migration now omits these keys, lists all of them in one note, and converts the rest of the config. Fallow 3.59 already reports the clones of these keys.

  A v3 dead-code baseline can have dependency entries without a source file. Such a baseline also stopped the migration. The migration now leaves that file unchanged. A required step names the file, the entries, and the command that saves it again.
- **`fallow migrate v4` keeps more comments in the config.** The migration removed the comment above a changed key in `fallow.toml`. It also removed the comments in the `ignoredClones` list in both config formats. Both now stay in their place.
