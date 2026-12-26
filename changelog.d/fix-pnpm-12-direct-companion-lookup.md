### Fixed

- **Direct `node_modules/.bin/fallow` calls find companions with pnpm 12 global virtual stores.**
  When `enableGlobalVirtualStore: true` is active in pnpm 12, the `.bin/fallow`
  shim starts the package from the store directory directly and passes the
  project `.pnpm/node_modules` path in `NODE_PATH`. The npm launcher now reads
  the first shim entry when it links to the running `fallow` package and
  resolves exact-version `fallow-type-aware` and `fallow-similar-code`
  companions in the same store. Global `fallow` installs still ignore
  companions from a cloned project. On Windows monorepos where `fallow` is
  installed only in a workspace package, use `pnpm exec fallow` or add `fallow`
  to the workspace root. (Closes [#7363](https://github.com/fallow-rs/fallow/issues/7363))
