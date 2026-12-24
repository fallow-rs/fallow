### Fixed

- **The MCP tool `fix_apply` writes no file after a cancel or a timeout.** In 4.0.0, the tool continued after the client cancelled the request or got `FALLOW_MCP_API_TIMEOUT`, and wrote every file of the plan later. The stop now ends the analysis and prevents the first write. When the writes started before the stop, the tool finishes all of them, so the project does not stay half fixed. The timeout error says which of the two happened. (Closes [#7509](https://github.com/fallow-rs/fallow/issues/7509))
