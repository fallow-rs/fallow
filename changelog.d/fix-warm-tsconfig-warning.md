### Fixed

- **A run with a warm cache now repeats the warning about a `tsconfig.json` that does not load.**
  Before, only the first run printed "tsconfig chain not fully loaded", although the problem was still there.
  A production run without a cache printed the same warning two times, and now prints it one time.
  (Closes [#6993](https://github.com/fallow-rs/fallow/issues/6993))
