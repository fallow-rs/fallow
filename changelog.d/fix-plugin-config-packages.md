### Fixed

- **`fallow dead-code` reads the packages and local modules that more tool configs name.** Fallow reported these packages and files as unused, for example the adapter of Commitizen, the `karma-*` plugins and the plugins of GraphQL Codegen. Fallow now reads them for Bun, c8, Capacitor, commit-and-tag-version, Commitizen, commitlint, CSpell, dependency-cruiser, GraphQL Codegen and Karma. (Closes [#7421](https://github.com/fallow-rs/fallow/issues/7421))
