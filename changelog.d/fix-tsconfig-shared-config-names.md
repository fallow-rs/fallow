### Fixed

- **A package that a shared TypeScript config extends is no longer reported as
  unused when the file name does not start with `tsconfig`.** Fallow now reads
  `extends` in each JSON file next to a `package.json` that has the shape of a
  TypeScript config, such as `node.json`.
  (Closes [#8048](https://github.com/fallow-rs/fallow/issues/8048))
