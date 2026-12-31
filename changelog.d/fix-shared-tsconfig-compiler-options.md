### Fixed

- **A package that only the compiler options of a shared TypeScript config name
  is no longer reported as unused when the file name does not start with
  `tsconfig`.** Fallow now also reads `types`, `jsxImportSource` and `plugins`
  in files such as `node.json`, as it does in `tsconfig.*.json`.
  (Closes [#8076](https://github.com/fallow-rs/fallow/issues/8076))
