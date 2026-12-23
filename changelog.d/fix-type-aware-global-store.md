### Fixed

- **Type-aware analysis reads the TypeScript library files when a package
  manager keeps each package in its own store directory.** An example is pnpm
  with `enableGlobalVirtualStore: true`. Before, the checker had no built-in
  types such as `Array`, and the result still had the status `complete`.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
- **A TypeScript project without the core library types is not `complete`.**
  When the checker cannot find a type such as `Array` or `Object`, the project
  is `unavailable` with the reason `blocking-diagnostics`. An example is a
  project with `noLib: true` that does not declare these types.
