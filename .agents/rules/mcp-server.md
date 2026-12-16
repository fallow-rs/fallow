---
paths:
  - "crates/mcp/**"
---

# MCP constraints

Search `docs/reference/mcp-internals.md` for the section on typed execution,
CLI fallback, resources, cancellation, telemetry, or Code Mode boundaries.
Read the live
`fallow_types::mcp_manifest::MCP_TOOLS` and `MCP_RESOURCES` for the catalogue;
keep schema and router parity tests authoritative.

- Keep adapters thin over shared API contracts. Conditional CLI routes are
  owned by `crates/mcp/src/tools/fallback_policy.rs`.
- Preserve structured errors, project-relative paths, filtering, and sibling
  tool parity. API deadlines do not promise to stop blocking work immediately.
- Treat descriptions and parameter schemas as public agent contracts.
- Use `files` to limit `similar_code` with `action: "find"`. Inspect candidates
  before judging equivalence; discovery never authorizes model setup or edits.
- Run MCP contract tests and the corresponding CLI behavior smoke.
