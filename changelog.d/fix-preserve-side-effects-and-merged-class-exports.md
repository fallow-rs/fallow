### Fixed

- **`fallow fix` preserves module side effects when removing import bindings.** JavaScript value imports and coupled value re-exports rewrite to bare side-effect imports with their original quotes and attributes. Declaration-level `import type` statements still delete cleanly. Ambiguous unread and inline-`type` TypeScript imports are withheld, and LSP quick fixes use retained module graph facts to withhold exports that another file still imports.
- **`fallow fix` keeps merged declarations exported while any merged namespace is in use.** Batch fixes, single-document quick fixes, and post-edit verification require unused-export evidence for every merged namespace before removing `export`. Independent declarations such as a type alias and a constant of the same name stay separate.
