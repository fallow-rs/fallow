### Fixed

- **`fallow migrate v4` no longer reports data in JSON files and `CODEOWNERS` as commands.** A path or a list below a key such as `extends`, `aliases`, `paths` or `words` gave required steps that no user can complete. The migration now skips the keys that hold only data. (Closes [#7517](https://github.com/fallow-rs/fallow/issues/7517))
