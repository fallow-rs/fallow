### Fixed

- **Persisted graph caches now invalidate when extraction semantics change.** The graph cache key includes `CACHE_VERSION` from extraction, so parser and extraction fixes do not stay hidden behind a warm graph cache.
