### Fixed

- **`fallow fix` preserves module evaluation order and runtime loads when removing unused re-exports.** Dropping the bare `import` fallback of a removed value re-export now requires an earlier runtime module load in source order (parsed from import and export syntax rather than substring matching), and narrowing a mixed value/type re-export to `type`-only specifiers prepends a bare `import` at the original statement position unless already loaded earlier or sourced from a declaration file.
