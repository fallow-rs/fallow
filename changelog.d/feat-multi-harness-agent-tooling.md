### Added

- `fallow setup agent install`, `fallow setup agent status`, and `fallow setup agent uninstall` now detect and configure OpenCode (`opencode`), Gemini CLI (`gemini`), and GitHub Copilot (`copilot`) alongside Claude Code, Codex, and Grok Build.
  - OpenCode configures `mcp.servers.fallow` in `opencode.json` (and `$XDG_CONFIG_HOME/opencode/opencode.json` or `~/.config/opencode/opencode.json` under `--user`), migrates fallow-shaped legacy `mcp.fallow` entries, and leaves `opencode.jsonc` untouched with a manual `opencode mcp add` hint.
  - Gemini CLI writes a managed `@AGENTS.md` import in `GEMINI.md` and registers `mcpServers.fallow` in `.gemini/settings.json` (or `~/.gemini/settings.json` under `--user`).
  - GitHub Copilot shares project `.mcp.json` with Claude Code without duplicating writes or falsely detecting Claude Code, and registers `$COPILOT_HOME/mcp-config.json` (or `~/.copilot/mcp-config.json`) under `--user`.
- Selective `fallow setup agent uninstall --harness <name>` keeps shared `AGENTS.md`, `.agents/skills/`, and `.mcp.json` files while another harness in the same scope still relies on them.

### Changed

- `fallow setup agent install`, `fallow setup agent status`, and `fallow setup agent uninstall` JSON envelopes bump `schema_version` from 2 to 3 because `evidence[].harness` adds `opencode`, `gemini`, and `copilot`.
