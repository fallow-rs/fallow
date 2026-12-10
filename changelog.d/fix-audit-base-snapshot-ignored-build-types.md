### Fixed

- **`fallow audit --brief` with type-aware analysis no longer reports an unchanged export in `public_api_changed` when its type comes from a linked workspace package.** The base snapshot now resolves a workspace package link of `node_modules` to the base version of the package. A path that Git ignores in a workspace package, such as the build output `dist/index.d.ts`, gets a link to the checkout path, because the base commit does not have it. A tracked file that only the head has stays out of the base. ([#6114](https://github.com/fallow-rs/fallow/issues/6114))
