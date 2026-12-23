### Breaking

- **The MCP tool `code_execute` returns the same header as each other Fallow report.** The response has `kind: "code-execute"`, `protocol_version: 1` and `schema_version: 1`, for a result and for a failed snippet. In version 3, `schema_version` was the string `mcp-code-execute/v1`, and the response had no `kind` and no `protocol_version`. A client that compares `schema_version` with the string must read `kind` instead.
