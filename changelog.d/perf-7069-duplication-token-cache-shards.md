### Performance

- **Fallow splits the duplication token cache into 32 shards.** A warm run
  loads shards in parallel and encodes only the shards that changed, so editing
  one file no longer re-encodes the whole cache into memory.
  (Refs [#7069](https://github.com/fallow-rs/fallow/issues/7069))
