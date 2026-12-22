### Performance

- **The duplication token cache is smaller and uses less memory.** The cache
  stored the source and the text of each token of every file. It now stores only
  the data that the clone search reads, and the run reads the source again only
  for the files that need it. A warm run also moves the tokens out of the cache
  and keeps no second copy. The first run after an upgrade builds the cache
  again. A run with `duplication.near` does not use the token cache.
  (Refs [#7069](https://github.com/fallow-rs/fallow/issues/7069))

### Changed

- **`duplication.minCorpusSizeForTokenCache` counts only the files that the
  duplication analysis reads.** It counted all discovered files, also the files
  that `duplication.ignore`, `duplication.ignoreDefaults` or
  `duplication.tests.ignore` skips. A project with fewer than 5,000 files after
  these filters no longer uses the token cache by default.
  (Refs [#7069](https://github.com/fallow-rs/fallow/issues/7069))
