### Fixed

- **`fallow dead-code` now recognizes environment packages in inline Vitest projects.** Before dependencies were installed, a project with `environment: 'edge-runtime'` in `test.projects` could report `@edge-runtime/vm` as unused.
