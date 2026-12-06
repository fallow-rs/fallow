### Performance

- Canonicalize the root in background report probes so CLI report output reuses precomputed git, config, plugin, and impact checks, combine git repository detection with identity lookup, read loose `origin/HEAD` directly, and reuse already-discovered workspace presence.
