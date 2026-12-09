---
paths:
  - "crates/core/src/analyze/**"
  - "crates/extract/src/visitor/**"
  - "crates/graph/src/graph/**"
  - "crates/graph/src/resolve/**"
---

# Detection constraints

- `docs/reference/detection-internals.md` documents each analyzer stage.
  Search it for the stage that you change, for example "Pipeline ownership",
  "Accuracy invariants", "Discovery and resolver fallback boundaries", or
  "Adding or changing an analyzer". Do not read the whole file.
- Fix the earliest incorrect pipeline layer.
- Preserve production, workspace, changed-file, suppression, baseline, audit,
  cache, LSP, MCP, and output-format parity.
- Update durable reference knowledge when an invariant changes.
