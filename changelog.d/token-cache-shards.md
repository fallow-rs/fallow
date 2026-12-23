### Performance

- **The duplication token cache needs less memory.** The cache is now a set of
  small files. A run holds only a part of the cache in memory at one time, and
  writes only the files with a changed entry. The first run with this version
  makes a new cache and removes the cache files of older versions.
  (Closes [#7069](https://github.com/fallow-rs/fallow/issues/7069))
