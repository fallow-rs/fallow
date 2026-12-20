### Performance

- **Runs with a warm duplication cache use less memory.** A run kept two copies
  of the cached tokens of each file. It now saves the cache first and then moves
  the tokens out of it. The cache format does not change.
