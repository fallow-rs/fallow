### Fixed

- **pnpm 12 `include` catalog delegation now resolves in catalog analysis.** Fallow reads local YAML files referenced by the `include` mapping in `pnpm-workspace.yaml` with selector filtering and canonical containment inside the workspace root, tracks those files in cache inputs, and keeps `fallow fix` read-only for delegated catalog entries.
- **Hidden dot-directory workspaces no longer report false-positive unused dependencies.** Workspaces wholly excluded by hidden-directory traversal are skipped for unused-dependency conclusions while keeping the skipped-dotdir coverage diagnostic and still analyzing workspaces explicitly included with negation patterns in `ignorePatterns`.
