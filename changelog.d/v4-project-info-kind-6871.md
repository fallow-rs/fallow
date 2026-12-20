### Changed

- **Project info reports now identify their kind.** The default
  `fallow project info --format json` report includes `"kind": "project-info"`
  at the root. The MCP `project` tool with `kind: "info"` and Node.js
  `project()` return the same field. Selections that include boundaries
  keep `"kind": "list-boundaries"`.
  (Closes [#6871](https://github.com/fallow-rs/fallow/issues/6871))
