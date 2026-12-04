### Changed

- **The experimental `tsrs` backend now tests and recommends `tsrs@7.1.0-beta.tsrs7`.** The install hint and sidecar development pin move from `7.1.0-beta.tsrs3` to `7.1.0-beta.tsrs7`, which matches Vite+ 1.9.0. The type-aware wire protocol is now version 13. Run `fallow type-aware setup` again to update a standalone companion, or install the matching `fallow-type-aware` package from npm.
