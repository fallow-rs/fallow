---
paths:
  - "crates/lsp/**"
---

# LSP constraints

- `docs/reference/lsp-internals.md` documents the protocol surfaces. Search it
  for the surface that you change, for example "Invariants", "Diagnostic
  metadata and document staleness", or "Editor parity boundary".
- Preserve diagnostic URI, range, message, code, and related-information
  identity across publication and code actions.
- Resolve project-relative paths against the workspace root.
- Keep push, pull, refresh, workspace-root selection, and single-root analysis
  equivalent.
- Verify with protocol-level and editor-facing tests.
