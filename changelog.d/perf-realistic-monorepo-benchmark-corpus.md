### Performance

- **Add a realistic monorepo benchmark corpus to CodSpeed simulation.** The new `fallow-benchmarks/realistic_monorepo` shard generates a deterministic 16-package pnpm workspace covering default and `--production` dead-code analysis, workspace and plugin discovery with `node_modules` pruning, and duplication detection under token-cache pressure.
