### Fixed

- **`fallow dead-code` no longer reports platform-specific native binary packages in `optionalDependencies` as unused.** Matches any `optionalDependencies` package whose name ends in a platform target tuple (`<os>-<arch>`, `<os>-<arch>-<abi>`, or `wasm32-wasi`), without maintaining a vendor list. Packages in `dependencies` or `devDependencies` and non-platform `optionalDependencies` stay flagged, and existing `ignoreDependencies` entries for matching optional platform packages are now reported as redundant.
