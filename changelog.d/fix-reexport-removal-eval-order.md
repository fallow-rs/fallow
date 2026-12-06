### Fixed

- **`fallow fix` preserves module evaluation order and runtime loads when removing unused re-exports.** Dropping the bare `import` fallback of a removed value re-export now requires an earlier surviving top-level runtime `import` or `export ... from` statement confirmed by the syntax tree (after accounting for bindings removed from earlier imports in the same pass), and narrowing a mixed value/type re-export to `type`-only specifiers prepends a bare `import` at the original statement position unless already loaded earlier or sourced from a declaration file.
