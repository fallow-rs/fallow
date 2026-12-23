### Changed

- **A TypeScript project is not `complete` when fallow does not read the types
  of a package that it uses.** The type checker does not read files outside the
  project, except the entries of a private pnpm global virtual store. A project
  that needs another package outside the project, for example one from
  `npm link`, is now `unavailable` with the reason `blocking-diagnostics`. The
  diagnostic names the package. With `typeAware.require = "complete"`, such a
  project now fails the gate.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))

### Fixed

- **Type-aware analysis reads the types of the dependencies in the global
  virtual store of pnpm.** Before, the result had the status `complete`
  without these types, and the API surface and the type coupling could miss
  evidence. Fallow reads a store only on Linux and macOS, and only when no
  other user can change it. On Windows, a project that uses such a store is
  `unavailable`, and the diagnostic names the packages. A run with the store
  now reads the types that were missing, so it needs more time and memory. In a
  public project with 20 TypeScript projects, the CPU time of the type checker
  went from 5.3 s to 44.9 s, and its peak memory from 0.3 GB to 2.8 GB. The same
  packages installed inside the project have the same cost.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
- **A direct call of `node_modules/.bin/fallow` finds the companion in the
  global virtual store of pnpm.** This applies to `fallow-type-aware` and
  `fallow-similar-code` on Linux and macOS. The companion must be in the same
  `node_modules` directory as the `fallow` that runs.
  (Refs [#7363](https://github.com/fallow-rs/fallow/issues/7363))
