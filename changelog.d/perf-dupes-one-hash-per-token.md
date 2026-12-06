### Performance

- **The duplication analysis keeps 8 bytes per token less in memory.** Each hashed token stored the index of its token, but that index was always the position of the hash. The analysis now reads the token at the same position, so each hash takes 8 bytes instead of 16. On a monorepo with 1.6 million tokens, the peak RSS of a bare run went down by about 8 MB. The output does not change. The token cache format changed, so the first run after the upgrade tokenizes the files again (`DUPES_CACHE_VERSION` 32).
