### Fixed

- **ESLint plugin now reads `settings` import resolvers and parsers inside flat-config arrays and helper wrappers.** Fallow extracts `import/resolver`, `import-x/resolver`, `import-x/resolver-legacy`, `import/parsers`, and `import-x/parsers` across exported flat-config arrays, `defineConfig`, `tseslint.config`, chained builders, local bindings, and legacy `overrides`. (Closes [#6631](https://github.com/fallow-rs/fallow/issues/6631))
