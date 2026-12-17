### Breaking

- **MCP rejects `workspace` on project-wide traces.** Remove this argument
  when migrating the 3.x tools `trace_export` and `trace_file` to `inspect`,
  or `trace_import_path`, `trace_error`, `trace_dependency` and `trace_clone`
  to `trace`. These tools checked the workspace name but returned results
  across the whole project. For scoped analysis evidence such as complexity,
  use `inspect` with `kind: "target"`.
  [#6893](https://github.com/fallow-rs/fallow/issues/6893)
