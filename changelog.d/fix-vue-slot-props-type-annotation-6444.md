### Fixed

- **`fallow dead-code` now counts imported types used in Vue slot props.**
  An annotation such as `#item="{ item }: { item: Row }"` keeps `Row` in use
  even when the script only imports it. The first run refreshes the extraction
  and graph caches to include these references.
  Thanks [@fgurr](https://github.com/fgurr) for the report.
  (Closes [#6444](https://github.com/fallow-rs/fallow/issues/6444))
