### Performance

- **`low-signal-test` costs less in a run without a cache.** The parse walked
  each file that has a variable with the name `context` or `test`, also when
  the file has no tests. It now walks only a file that registers a test, and it
  does less work for each test. The findings do not change.
