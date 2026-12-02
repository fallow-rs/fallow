### Fixed

- **`fallow mutation` no longer runs stale code through the compile cache of `@babel/register`.** The cache keys an entry on the file name and the mtime, not on the source text. Before, a run with `@babel/register` in `NODE_OPTIONS` and a warm cache got the stored output of each original file, with no probes and no mutants. Each test then covered no mutant, and fallow reported the mutants as `no coverage` with no error. Fallow now sets `BABEL_DISABLE_CACHE=1` for the mutation companion and each process that it starts, so Babel compiles the instrumented source of each file. The setting also keeps instrumented output out of the cache of the project. Babel 7 and Babel 8 read the variable.
  (Closes [#5549](https://github.com/fallow-rs/fallow/issues/5549))
