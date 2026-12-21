### Fixed

- **pnpm 12 `include` catalog delegation now resolves in catalog analysis.** Fallow reads local YAML files from `include` in `pnpm-workspace.yaml` with selector filtering and workspace containment. Included files invalidate caches and stay read-only in `fallow fix`.
- **Hidden dot-directory workspaces no longer report false-positive unused dependencies.** Fallow skips unused-dependency conclusions for workspaces excluded by hidden-directory traversal. The skipped-dotdir diagnostic stays active, and negation rules in `ignorePatterns` still opt workspaces in.
