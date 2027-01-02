### Changed

- **The `fallow` binary of a GitHub release also starts the LSP and MCP servers.** The `fallow-<platform>` assets and the `fallow` file of the release archives are now the same binary that the npm packages ship. `fallow lsp-server` and `fallow mcp-server` start the servers. `fallow setup agent` can register this binary as the MCP launcher when its file name is `fallow` and no `fallow-mcp` is found. The analysis commands give the same output as before. The file is 10% to 20% larger, which depends on the platform. The asset names do not change.
