### Fixed

- **`fallow setup agent install` writes an MCP entry that accepts server options.** The project entry was `npx --no fallow-mcp`. npm read an option after `fallow-mcp` as its own, so `--read-only` had no effect and the server still offered `fix_apply` and `feedback`. The entry is now `npx --no -- fallow-mcp`, and the next `fallow setup agent install` replaces an entry in the old form. If you added options to the entry, put `"--"` before `"fallow-mcp"` in `args`. (Closes [#7508](https://github.com/fallow-rs/fallow/issues/7508))
