---
paths:
  - "crates/core/**"
---

# Core constraints

- Follow `crates/core/AGENTS.md`. Search `docs/development/repo-map.md` and
  the matching reference under `docs/reference/` for the section that you
  change.
- Keep project discovery and analysis in `fallow-core` free of user-project
  code execution. Opt-in code config evaluation runs in `fallow-code-mode` via
  `fallow-engine`, never inside `fallow-core`.
- Preserve workspace, suppression, baseline, cache, and output parity.
