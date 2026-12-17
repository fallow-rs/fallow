### Breaking

- **MCP impact closure rejects `workspace`.** When replacing the 3.x
  `impact_closure` tool with `inspect` and `kind: "impact-closure"`, remove
  `workspace` and rename `path` to `file`. The trace follows consumers
  across the project.
  [#6885](https://github.com/fallow-rs/fallow/issues/6885)
