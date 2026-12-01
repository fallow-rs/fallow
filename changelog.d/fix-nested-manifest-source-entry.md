### Fixed

- **A sub-path package with its own `package.json` keeps its public API.** A root `exports` target such as `./compat/dist/compat.mjs` can be the `main` or `module` file of a nested `package.json` that is not a workspace member. When that manifest has a `source` field, fallow now uses the `source` file as the public entry. Before, the target mapped to the source index of the root package, so fallow reported the exports of the sub-path source as unused and its files as unused. A `package.json` without `source` in a deeper folder, such as a `{"type":"commonjs"}` marker, does not stop the search.
  (Closes [#5626](https://github.com/fallow-rs/fallow/issues/5626))
