### Breaking

- **MCP file parameters** ([#6798](https://github.com/fallow-rs/fallow/issues/6798)). For `inspect` with `kind: "impact-closure"`, replace `path` with `file`. For `analyze` with `kind: "dead-code"` or `kind: "architecture"` and for `project` with `view: "suppressions"`, replace `file` with `files`. For `security` and `similar_code` with `action: "find"`, replace `paths` with `files`. For `project` with `view: "info"`, replace `files: true` with `sections: ["files"]`. Mutation plans still accept files and directories in `paths`.
