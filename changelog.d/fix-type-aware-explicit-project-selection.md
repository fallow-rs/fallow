### Fixed

- **Explicit `--type-aware-project` selection now handles solution configs, directories, and duplicate paths.** Solution-style `tsconfig.json` files (`files: []` with `references`) recursively resolve their in-root referenced leaf projects with cycle detection, or emit an actionable warning when no valid leaf project exists. Directory paths are rejected with exit code 2, and equivalent project path spellings are normalized and deduplicated in order before dispatch.
