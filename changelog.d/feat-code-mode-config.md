### Added

- Support opt-in JavaScript and TypeScript code configs (`fallow.config.ts`, `fallow.config.mts`, `fallow.config.js`, `fallow.config.mjs`) evaluated in a worker child process using Node.js (>= 22.6), Bun (>= 1.1), or Deno (>= 2.0).
- Add `--code-config <allow|deny>` on the CLI, `FALLOW_CODE_CONFIG` for the CLI and MCP server, `codeConfig` in LSP `initializationOptions` and the Node API, and the `machine`-scoped `fallow.codeConfig` VS Code setting gated by Workspace Trust.
- Preserve existing 4.x behavior when CLI trust is unset: Fallow skips discovered code configs with a notice and refuses automatic `fallow fix` writes to code configs.
- Evaluate head and base code configs during `fallow audit` weakening checks and trigger the own-config pass when an imported config helper or read file changes.
- Enforce `FALLOW_CODE_CONFIG=deny` in the GitHub Action and GitLab template for untrusted pull request and fork merge request events.
