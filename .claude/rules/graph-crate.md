---
paths:
  - "crates/graph/**"
---

# Graph constraints

- Follow `crates/graph/AGENTS.md`. Search `docs/development/repo-map.md` and
  `docs/reference/detection-internals.md` (for example "Discovery and resolver
  fallback boundaries") for the stage that you change.
- Preserve deterministic graph traversal, workspace boundaries, and cycle
  reporting.
- Keep resolution conservative across package managers and platform-specific
  extensions.
