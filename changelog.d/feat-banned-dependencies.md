### Added

- **Top-level `bannedDependencies` configuration.** Declare banned packages in `.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, or `.fallow.toml`. Use either a pattern list or an object map with reason strings or structured rules. Structured rules support `reason`, `replacement`, `severity`, `files`, `exclude`, `zones`, `workspaces`, `allowWorkspaces`, `sections`, and `ignoreTypeOnly`. Fallow checks root and workspace `package.json` manifests, including inline and catalog `npm:` aliases. Fallow also checks source imports, re-exports, `require()`, literal `import()`, `require.resolve()`, and `import.meta.resolve()`. Findings appear in `policy_violations[]` with `pack: "banned-dependencies"`, `kind: "banned-dependency"`, and default `error` severity. They integrate with `fallow architecture`, `fallow audit`, `fallow guard`, `fallow explain`, SARIF, CodeClimate, LSP, and MCP.

### Changed

- **Schema and extraction cache version bumps.** Adding `"banned-dependency"` to `PolicyRuleKind` bumps `CHECK_SCHEMA_VERSION` from 11 to 12, `ARCHITECTURE_SCHEMA_VERSION` from 2 to 3, and `REVIEW_BRIEF_SCHEMA_VERSION` from 14 to 15. `AUDIT_SCHEMA_VERSION` and `COMBINED_SCHEMA_VERSION` stay unchanged. Storing raw non-relative `require.resolve()` and `import.meta.resolve()` specifiers on extracted modules bumps `CACHE_VERSION` from 526 to 527.
