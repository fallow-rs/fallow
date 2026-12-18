### Added

- **Scope the MCP server with `--read-only` and `--toolsets`.** Pass `--read-only` (`FALLOW_MCP_READ_ONLY=1`) to hide write tools (`fix_apply` and `feedback`), or `--toolsets <csv>` (`FALLOW_MCP_TOOLSETS`) to expose only selected toolsets and tools. Disabled tools are omitted from `tools/list` and server instructions, rejected on `tools/call`, and refused inside `code_execute`. Unknown MCP server flags or toolset names now exit with code 2 at startup.

### Changed

- **Compact MCP discovery and responses.** `tools/list` now drops redundant nullable schema wrappers and keeps every tool description within 250 characters, bringing the payload under 24,000 bytes. Every tool explicitly sets `readOnlyHint`, `destructiveHint`, and `openWorldHint` (`openWorldHint: true` only on `code_execute`, `coverage`, `feedback`, and `inspect`). MCP tool responses and Code Mode host calls omit static `_meta` documentation prose (`docs`, `field_definitions`, `metrics`, `rules`) while keeping runtime metadata such as `_meta.type_aware`, and `type_aware.version` omits `null` when absent.
