---
paths:
  - "crates/mcp/**"
---

# MCP constraints

- `docs/reference/mcp-internals.md` documents each tool and resource. Search it
  for the tool that you change, for example "Contract rules", "Resources",
  "Root scope", or "Verification". Do not read the whole file.
- Keep tools thin over public API or CLI contracts.
- Return structured JSON and preserve exit, timeout, filtering, and sibling-tool
  parity.
- Treat descriptions and parameter schemas as public agent APIs.
- Resources are static in-process reference material: keep
  `fallow_types::mcp_manifest::MCP_RESOURCES` and `crates/mcp/src/resources.rs`
  in sync and regenerate contracts after a catalogue change.
- Run MCP contract tests plus the corresponding CLI behavior smoke.
