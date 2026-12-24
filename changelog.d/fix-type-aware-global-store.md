### Fixed

- **Type-aware analysis reads the TypeScript library files when a package
  manager keeps each package in its own store directory.** An example is pnpm
  with a global virtual store. Before, the checker had no built-in types such
  as `Array`, and the result still had the status `complete`.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
- **A TypeScript project without the core library types is not `complete`.**
  When the checker cannot find a type such as `Array` or `Object`, the project
  is `unavailable` with the reason `blocking-diagnostics`. An example is a
  project with `noLib: true` that does not declare these types. This applies
  also with `noCheck: true`. With `typeAware.require = "complete"`, such a
  project now fails the gate, and the exit code is 1.
- **Type-aware analysis warns when it does not read the types of a package.**
  The checker does not read files outside the project. With a global package
  store, this includes the types of the dependencies. The warning is in
  `_meta.type_aware.warnings`. It names up to five packages, or gives the path
  of a file that is not in a package. It also says how to include them: with
  pnpm, turn off the global virtual store. This release does not read these
  types from a global store, and the status and the exit code do not change. A
  result can thus be incomplete and still say `complete`.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
- **The error for a missing companion names `pnpm exec fallow`.** A pnpm
  project can have the companion while a direct call of
  `node_modules/.bin/fallow` does not find it. Before, the error told the user
  to install the package again. A direct call still does not find the companion
  in this release. This applies to `fallow-type-aware` and
  `fallow-similar-code`, and to the type-aware check of `fallow doctor`.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
