---
paths:
  - "crates/cli/**"
---

# CLI constraints

- Follow `crates/cli/AGENTS.md`.
- `docs/reference/cli-internals.md` documents each CLI subsystem. Search it
  for the section of the subsystem that you change, for example "Invariants",
  "Analysis selection", "JSON report file", "Global option support", or
  "Verification". Do not read the whole file.
- Preserve structured JSON errors on stdout and human errors on stderr.
- Treat paths, filtering, exit codes, schemas, generated types, Action scripts,
  GitLab scripts, and MCP callers as one compatibility surface.
- `docs/development/quality-gates.md` has the gate commands. Search it for
  the CLI, output-format, companion, and real-project gates that you need.
