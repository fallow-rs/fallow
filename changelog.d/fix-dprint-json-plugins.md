### Fixed

- **The packages that a dprint config names count as used.** Fallow now reads
  the `plugins` and `extends` entries of `dprint.json`, `dprint.jsonc`,
  `.dprint.json` and `.dprint.jsonc`. A path into `node_modules` and an `npm:`
  specifier without a version credit the package. Before, each package gave a
  false `unused-dev-dependency`.
  (Closes [#7380](https://github.com/fallow-rs/fallow/issues/7380))
