### Fixed

- Bound recursive `tsconfig.json` inheritance, project reference, and path-alias directory traversal with canonical cycle detection and hop limits so cyclic symlinks or self-referential manifests terminate cleanly.
