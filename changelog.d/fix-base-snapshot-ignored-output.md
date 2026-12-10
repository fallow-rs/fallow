### Fixed

- **`fallow audit --brief` with type-aware analysis now invalidates its base snapshot cache when an ignored build output of a linked workspace package changes.** The cache key now records workspace symlinks in materialized `node_modules` directories and a bounded metadata fingerprint of Git-ignored files below those linked workspace packages. Runs without changes to ignored outputs continue to reuse the cached base snapshot. ([#6122](https://github.com/fallow-rs/fallow/issues/6122))
