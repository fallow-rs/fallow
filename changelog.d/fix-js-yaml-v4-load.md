### Fixed

- **Do not flag `js-yaml` v4 `load()` / `loadAll()` without an unsafe `schema` option.**
  `fallow security` now resolves the project or workspace `js-yaml` major version from installed `node_modules`, `package.json`, or `pnpm-workspace.yaml` catalogs, and skips `unsafe-deserialization` on `js-yaml` >= 4 unless an explicit non-safe `schema` option is passed.
  `js-yaml` 3.x calls with an explicit safe schema (`SAFE_SCHEMA`, `FAILSAFE_SCHEMA`, `JSON_SCHEMA`, `CORE_SCHEMA`) are also excluded, and `CACHE_VERSION` is bumped from 545 to 546.
  (Closes [#6397](https://github.com/fallow-rs/fallow/issues/6397))
