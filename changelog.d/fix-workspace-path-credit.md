### Fixed

- **`fallow dead-code` no longer reports a workspace dependency as unused when a TypeScript path alias reaches it.** An import or a re-export that resolves through `paths` to the source of another workspace now uses the declared package name of that workspace. The alias scope and the directory name can differ from the package name. This also applies to a file in the root project.
  Bumped `GRAPH_CACHE_VERSION` to `170` (persisted package usage changed).
