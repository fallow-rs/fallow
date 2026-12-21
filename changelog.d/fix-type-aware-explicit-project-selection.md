### Fixed

- **Explicit `--type-aware-project` selection now handles solution configs, directories, and duplicate paths.** Solution-style `tsconfig.json` files resolve only their in-root referenced leaf projects with cycle detection. When no valid leaf project exists, Fallow emits an actionable warning. Directory paths fail with exit code 2. Duplicate project path spellings normalize and deduplicate in order before dispatch.
