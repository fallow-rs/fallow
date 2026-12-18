---
paths:
  - "crates/core/src/plugins/**"
  - "crates/config/src/external_plugin/**"
---

# Plugin constraints

`npm/fallow/capabilities.json` has the plugin count and the plugin list.

- `docs/reference/plugin-internals.md` has the config facts of each plugin, and
  one section for each tool with special handling. Search it for the plugin that you change, and
  read "Discovery and activation" and "Invariants". Do not read the whole file.
- Verify every documented default config location.
- Keep activation, entry points, dependency credit, and path aliases bounded by
  the project root.
- Add fixtures for each supported config shape.
- Preserve external plugin schema and built-in plugin parity.
