### Performance

- **Reuse persistent type-aware sidecar sessions across MCP tool calls.** The
  MCP server keeps a bounded LRU pool of `TypeAwareSession` processes keyed by
  canonical project root, invalidating changed source files incrementally and
  rebuilding on configuration changes, and terminates pooled sidecars on server
  shutdown.
- **Move LSP `textDocument/codeLens` disk reads off Tokio runtime threads.** The
  LSP server extracts a per-file Code Lens snapshot under short read locks,
  reuses verified open document text in memory, and runs `PositionMapper` file
  reads on `tokio::task::spawn_blocking`.
