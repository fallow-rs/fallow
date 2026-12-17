### Fixed

- **Fallow recognizes workspace dependencies used through TypeScript path aliases.** Imports and re-exports that resolve to another workspace’s source count toward its declared package name even when the alias scope and directory name differ.
