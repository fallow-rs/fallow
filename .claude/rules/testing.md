---
paths:
  - "**/tests/**"
  - "**/*_test.rs"
  - "**/tests.rs"
  - "tests/fixtures/**"
---

# Testing conventions

- Follow `tests/AGENTS.md` and the nested `AGENTS.md` of the affected crate.
- `docs/development/quality-gates.md` has the test commands. Search it for
  "Canonical commands" and "Test evidence". Do not read the whole file.
- Test behavior through the narrowest stable public API, engine, or CLI
  surface that proves the contract.
- Normalize volatile values and platform-specific paths in assertions and
  snapshots.
