### Changed

- **`fallow trace FILE:SYMBOL` shows up to 50 resolved callee hops by default.**
  Fallow lists direct imports first and reports the number of omitted hops in `callees_omitted`.
  Use `--limit 0` for the full list. The MCP `trace` tool accepts `kind: "symbol-chain"` with `callers`, `callees`, `depth` and `limit`.
  (Closes [#7744](https://github.com/fallow-rs/fallow/issues/7744))
