### Fixed

- **`fallow dead-code` reads the `paths` and `baseUrl` of a `jsconfig.json`.** An import through an alias of this file gave a false `unresolved-import`, and the imported file a false `unused-file`. The `tsconfig.json` wins when a directory has both files. A `jsconfig.json` without `paths` and `baseUrl` does not hide the aliases of a config in a parent directory. (Closes [#7373](https://github.com/fallow-rs/fallow/issues/7373))
