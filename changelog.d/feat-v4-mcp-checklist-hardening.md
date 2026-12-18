### Added

- **Scope the MCP server with `--read-only` and `--toolsets`.** Pass `--read-only` (`FALLOW_MCP_READ_ONLY=1`) to hide write tools (`fix_apply` and `feedback`), or `--toolsets <csv>` (`FALLOW_MCP_TOOLSETS`) to expose only selected toolsets and tools. Disabled tools are omitted from `tools/list` and server instructions, rejected on `tools/call`, and refused inside `code_execute`. Unknown MCP server flags or toolset names now exit with code 2 at startup.

### Changed

- **Compact MCP discovery and responses.** `tools/list` now drops schemars numeric format noise, inlines nullable string-enum references while preserving explicit `null` acceptance, and keeps every tool description within 250 characters, bringing the payload under 24,000 bytes. Every tool explicitly sets `readOnlyHint`, `destructiveHint`, and `openWorldHint` (`openWorldHint: false` on `explain`, `true` on tools that accept `allow_remote_extends` or contact external services). MCP tool responses and Code Mode host calls omit static `_meta` documentation prose (`docs`, `field_definitions`, `metrics`, `rules`, `feature_flags`) while keeping runtime metadata such as `_meta.type_aware`.
