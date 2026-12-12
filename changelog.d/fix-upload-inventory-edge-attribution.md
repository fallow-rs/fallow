### Fixed

- **`fallow coverage upload-inventory --with-callers` no longer gives import edges to callbacks.** Fallow names a callback after the call that receives it, so `withRetry(async () => {})` gives a callback with the name `withRetry`. An import of `withRetry` then attributed to the export and to each callback of the same name. Now the import attributes only to the export. ([#6295](https://github.com/fallow-rs/fallow/issues/6295))
