### Fixed

- **Node and MCP reject `workspace` on impact closure.** Omit it from
  `impactClosure({ file })` and from MCP `inspect` with `kind: "impact-closure"`.
  Both trace consumers across the project. A workspace selection previously
  validated package names without filtering the report.
  [#6885](https://github.com/fallow-rs/fallow/issues/6885)
