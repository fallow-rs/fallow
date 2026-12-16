### Added

- **MCP evaluation harness**: Added an MCP evaluation track (`--surface mcp`) to `scripts/skill-eval.mjs` with a stdio JSON-RPC proxy (`mcp-proxy.mjs`), synchronous session runner (`mcp-client.mjs`), multi-trial aggregation (`--trials`), paired binary A/B mode (`--arm-a-mcp-bin` / `--arm-b-mcp-bin`), and process metrics (call count, error rate, recovery, duplicate calls, payload bytes, truncation, and `tools/list` wire size).
