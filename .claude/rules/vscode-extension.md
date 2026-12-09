---
paths:
  - "editors/vscode/**"
---

# VS Code constraints

- Follow `editors/vscode/AGENTS.md`. Search `docs/reference/vscode-internals.md`
  for the subsystem that you change.
- Preserve both push and pull diagnostic behavior. VS Code reads open
  documents through pull diagnostics (LSP 3.17). An editor without pull
  support reads only push diagnostics.
- Keep binary installation atomic, verified, and cross-process safe.
- Run TypeScript, codegen, extension, platform, and LSP integration checks.
