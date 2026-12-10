### Fixed

- **`fallow audit --brief` with type-aware analysis no longer reports an unchanged export in `public_api_changed` when its type comes from a linked workspace package.** The base checker now reads the base version of the package through its `node_modules` link. A file of the package that Git ignores, such as `dist/index.d.ts`, has no base version, so the base checker reads it from the checkout. A tracked file that the base does not have stays missing. ([#6114](https://github.com/fallow-rs/fallow/issues/6114))
