---
paths:
  - "crates/extract/**"
---

# Extraction constraints

- Follow `crates/extract/AGENTS.md`.
- `docs/reference/extract-internals.md` documents the parsers and the
  embedded-source handling. Search it for the syntax or parser that you change,
  for example "Invariants" or "Embedded-source and import regression
  boundaries".
- Keep cache keys and `CACHE_VERSION` aligned with serialized extraction data.
- Preserve source maps, BOM behavior, and framework embedding.
- Check reachability after extraction, not only visitor output.
