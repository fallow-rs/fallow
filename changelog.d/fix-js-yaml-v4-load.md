### Fixed

- **`fallow security` no longer reports `js-yaml` v4 `load()` and `loadAll()` without an unsafe `schema` option.**
  `fallow security` now resolves the project or workspace `js-yaml` major version from installed `node_modules`, `package.json`, or `pnpm-workspace.yaml` catalogs, and skips `unsafe-deserialization` on `js-yaml` >= 4 unless an explicit non-safe `schema` option is passed.
  `js-yaml` 3.x calls with an explicit safe schema (`SAFE_SCHEMA`, `FAILSAFE_SCHEMA`, `JSON_SCHEMA`, `CORE_SCHEMA`) are also excluded. Fallow parses each file again on the first run after the upgrade.
  Thanks [@remorser58](https://github.com/remorser58) for the patch in [#6420](https://github.com/fallow-rs/fallow/pull/6420).
  (Closes [#6397](https://github.com/fallow-rs/fallow/issues/6397))
