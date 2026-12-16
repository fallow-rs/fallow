### Fixed

- **The parse cache preserves literal backslashes in Unix filenames.** A file named
  `a\b.ts` could overwrite the entry for `a/b.ts`. After a case-only rename
  on a case-insensitive volume, the cache also drops the old spelling.
  Fallow rebuilds older parse caches once to discard ambiguous keys.
  (Ref [#6825](https://github.com/fallow-rs/fallow/issues/6825))
