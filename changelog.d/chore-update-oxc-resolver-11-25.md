### Changed

- **Update `oxc_resolver` to 11.25.0 and read `TsConfig::diagnostics()`.**
  Fallow uses `TsconfigDiscovery::AutoStrict` so files outside tsconfig scope
  keep their previous resolution rules. When a tsconfig reports diagnostics for
  a missing or circular `extends` target, Fallow logs the warning and runs the
  tsconfig path-alias fallback. A `jsconfig.json` that sets no `paths`,
  `baseUrl` or `rootDirs` still does not hide the `tsconfig.json` above it.
  Bumps `GRAPH_CACHE_VERSION` so existing graph caches rebuild.
  (Closes [#7419](https://github.com/fallow-rs/fallow/issues/7419))
