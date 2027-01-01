### Performance

- **Fresh Vitest 5 forks can reuse compiled JavaScript during `fallow mutation`.** On Node versions that support flushing the compile cache, each companion keeps a private cache until it exits. Fallow respects existing Node cache settings and skips this optimization when V8 coverage is active. Mutants still get the same isolated confirmation runs. ([#6853](https://github.com/fallow-rs/fallow/issues/6853))
