### Changed

- **v4 MCP validation hints**: Make legacy parameter hints kind-aware, suggest nearest selector values and parameter names (including `camelCase` to `snake_case`), detect `kind`/`view`/`action` selector swaps, report all unknown parameters together and all missing required parameters together, validate primitive types, array items, and non-negative integer bounds with exact parameter context, suggest nearest tools in `call_tool` and `explain`, and point validation errors to `explain`.
