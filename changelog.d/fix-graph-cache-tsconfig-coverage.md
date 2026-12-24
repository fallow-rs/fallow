### Fixed

- **Warm runs use the graph cache again on projects with some common `tsconfig` shapes.** One tsconfig input that the cache key did not cover made Fallow store no graph cache for the whole project, so each run resolved every import again. This occurred for `"extends": ".."` and `"extends": "."`. It also occurred for a preset package that one workspace has installed and another does not, and for an installed package without the config that `extends` names. (Closes [#7418](https://github.com/fallow-rs/fallow/issues/7418))
- **A warm run sees a config that appears later in a preset package.** When a build step or a manual copy created the config that a package `extends` needs, a warm run could keep the old path aliases and report wrong findings. The cache now records what the lookup found and did not find, and the content of each package manifest that selects a config.
- **`"extends": ".."` and `"extends": "."` name a directory in each place that reads the `extends` chain.** Fallow follows the rule of TypeScript: the `tsconfig` field of the `package.json` in that directory, then its `tsconfig.json`. Before, only import resolution read this parent config. Import resolution itself still reads `tsconfig.json` and not the `tsconfig` field.

### Added

- **`--performance` names the reason when a run stores no graph cache.** The human table and the `graph_cache_skip` field of the JSON give the reason, and the path when a tsconfig input is the cause.
