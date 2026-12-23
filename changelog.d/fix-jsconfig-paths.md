### Fixed

- **`fallow dead-code` reads the `paths` and `baseUrl` of a `jsconfig.json`.** An import through an alias of this file gave a false `unresolved-import`, and the imported file a false `unused-file`. The `tsconfig.json` wins when a directory has both files. A `jsconfig.json` without `paths` and `baseUrl` does not hide the aliases of a config in a parent directory. (Closes [#7373](https://github.com/fallow-rs/fallow/issues/7373))
- **Two alias errors are fixed for `tsconfig.json` too.** A malformed `extends` target made each relative import unresolved. With `baseUrl: "src"`, an import of `assets/data.json` gave a false `unlisted-dependency` for `assets`. (Refs [#7373](https://github.com/fallow-rs/fallow/issues/7373))
- **A `"*"` alias no longer hides a missing relative import when the `extends` target is missing.** Such an import now gives an `unresolved-import`. (Refs [#7373](https://github.com/fallow-rs/fallow/issues/7373))
