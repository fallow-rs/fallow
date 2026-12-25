### Performance

- **The graph cache now probes and reads resolution input files in parallel.** Warm runs sort the collected inputs before hashing, so the graph cache key stays identical and existing caches remain valid. Closes #7493.
