---
paths:
  - "**/*.rs"
  - "Cargo.toml"
  - ".clippy.toml"
---

# Rust code quality

- `docs/development/quality-gates.md` has the gate commands and the repository
  conventions. Search it for the section that you need, for example
  "Canonical commands", "Rust conventions", "Hook parity", "File size",
  "Rust structure", or "Test evidence". Do not read the whole file.
- Follow the nested `AGENTS.md` of the crate. Search its reference under
  `docs/reference/` for the section that you change.
- Treat the Rust source assertions, workspace lint configuration, and build
  profiles as the source of truth. Do not duplicate their current values here.
- Keep lint suppressions narrow and justified.
- Normalize paths in cross-platform assertions.
- Update durable shared references when an invariant changes.
