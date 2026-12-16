### Added

- **Select duplication rules in Node and MCP.** With `kind: "duplication"`,
  use `onlyRules` or `skipRules` in Node and `only_rules` or `skip_rules` in MCP.
  Select `code-duplication` for clones or `suppressions` for both marker rules.
  The gates use the same findings as the CLI.

### Fixed

- **Keep duplication marker IDs stable across checkouts.** The CLI now uses
  project-relative paths for marker IDs, as Node and MCP do.
