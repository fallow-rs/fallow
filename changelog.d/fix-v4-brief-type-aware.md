### Fixed

- **The review views of `fallow audit` report the type-aware pass that ran.** The JSON of `--brief`, `--walkthrough`, `--walkthrough-guide`, `--walkthrough-file` and `--decisions` always contained `type_aware.enabled: false`. It now contains the same `type_aware` status as `fallow audit`. The `audit` tool of the MCP server and the Node.js bindings have the same correction for the brief. (Closes [#6951](https://github.com/fallow-rs/fallow/issues/6951))
