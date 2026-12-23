### Fixed

- **Warm runs use the graph cache again on projects with two common `tsconfig` shapes.** One tsconfig input that the cache key did not cover made Fallow store no graph cache for the whole project, so each run resolved every import again. This occurred for `"extends": ".."` or `"extends": "."`, and for a preset package that one workspace has installed and another does not. Fallow now reads `"."` and `".."` as a directory, as TypeScript does, so it also uses the path aliases from that parent config. Import resolution already read that parent, so the findings that depend only on it stay the same. (Closes [#7418](https://github.com/fallow-rs/fallow/issues/7418))

### Added

- **`--performance` names the reason when a run stores no graph cache.** The human table and the `graph_cache_skip` field of the JSON give the reason and the path of the input that the cache key does not cover.
