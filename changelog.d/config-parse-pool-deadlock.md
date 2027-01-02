### Fixed

- **fallow no longer hangs on a large Mocha config when it runs with one thread.**
  With `--threads 1`, or on a machine with one CPU, a Mocha config of more than about 15 KB
  stopped the analysis forever. The only worker waited for the config parser, and the parser
  waited for that worker. A Mocha config that a library or a test reads could stop at any size.
