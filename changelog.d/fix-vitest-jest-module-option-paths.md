### Fixed

- **Resolve path expressions in Vitest and Jest module options.** Vitest and Jest configs can pass local module paths through `path.resolve(__dirname, ...)`, `path.join(...)`, or `fileURLToPath(new URL(..., import.meta.url))` in options such as `snapshotSerializers`, `environment`, `runner`, `transform`, and `resolver`. Fallow now resolves those path expressions as plugin setup files instead of ignoring them and reporting false `unused-export` findings on their exports.
