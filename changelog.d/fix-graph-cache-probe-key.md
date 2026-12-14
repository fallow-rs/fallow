### Fixed

- **Fallow reuses the graph cache for imports such as `./bin/../dist/missing`.**
  Fallow checks the directory before it reuses the result.
  Concurrent analyses keep separate records of missing files.
