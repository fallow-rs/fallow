---
paths:
  - "crates/core/**"
---

# Core constraints

- Follow `crates/core/AGENTS.md`. Search `docs/development/repo-map.md` and
  the matching reference under `docs/reference/` for the section that you
  change.
- Keep project discovery and analysis free of user-project code execution.
  Optional code-config evaluation belongs only in `fallow-code-mode` behind
  explicit trust opt-in, never in `fallow-core`.
- Preserve workspace, suppression, baseline, cache, and output parity.
