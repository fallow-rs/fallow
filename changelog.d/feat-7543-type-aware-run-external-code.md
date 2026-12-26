### Added

- **Trusted `tsrs` type-aware runs can opt into TypeScript content mappers (`TS18068`).** Pass `--type-aware-run-external-code` or set `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1` to forward `runExternalCode: true` to `tsrs` backend API instances (for example `@vue/content-mapper`). External code execution stays off by default, cannot be enabled from repository config files or MCP tool parameters, is stripped by VS Code in Restricted Mode, is ignored by non-`tsrs` backends, bypasses the warm session pool, and isolates audit base-snapshot cache keys.
  (Closes [#7543](https://github.com/fallow-rs/fallow/issues/7543))
