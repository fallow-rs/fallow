### Added

- **Fallow now reads the grouped `overrides` and `catalog` forms of pnpm 12 in `pnpm-workspace.yaml`.** pnpm 12.24.0 and later read override entries from `overrides.rules` and default catalog entries from `catalog.entries` when that key holds a mapping. Before, Fallow read `rules`, `unused`, `mode`, and `defaultSaveTarget` as package names and reported them, and it did not check the nested entries. Now `unused-dependency-override`, `misconfigured-dependency-override`, `unused-catalog-entry`, `unresolved-catalog-reference`, and `fallow fix` use the nested entries. The flat forms do not change. (Closes [#6232](https://github.com/fallow-rs/fallow/issues/6232))

### Fixed

- **Fallow now reads plain scalar keys such as `123` in the `overrides` and catalogs of `pnpm-workspace.yaml`.** pnpm reads such a key as a package name. Before, Fallow skipped the key. An override `123: "catalog:"` then did not count as a user of the catalog entry `'123'`, and `fallow fix` removed an entry that pnpm needs. A `catalog:` reference to an unquoted numeric entry was also reported as unresolved.
