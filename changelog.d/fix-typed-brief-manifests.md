### Fixed

- **The review brief and the decision surface of the MCP server apply the workspace selection to dependency changes.** They listed the manifests of other workspaces and of ignored workspaces. They also gave no entry for a new package that starts from a template file. The same applies to the brief of the Node API, and to both reports of the Rust API.
- **`fallow audit` no longer lists the dependencies and workspace packages that an uncommitted merge of the base branch brings in.** The review brief, the decision surface and `workspace_changes` named them as changes of the branch. The same applies to `workspace_changes` of the MCP server, the Node API and the Rust API.
