### Fixed

- **`fallow audit --brief` with type-aware analysis no longer reports an unchanged export in `public_api_changed` when its type comes from a dependency.** The base pass runs in a snapshot whose `node_modules` directories link to the checkout. The type-aware companion now reads these link targets with the read scope of the head pass, and sees them at the same paths as in the head pass. A path outside the snapshot and outside the checkout stays out of scope. ([#6106](https://github.com/fallow-rs/fallow/issues/6106))
