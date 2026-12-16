### Fixed

- **A named re-export behind a shadowed `export *` in a re-export cycle is now reported as unused.**
  A barrel's own declaration shadows its `export * from './source'`, so the star no longer forwards references to a source whose same-named export resolves back to that declaration through a re-export cycle.
  Bumped `GRAPH_CACHE_VERSION` to `169` (persisted graph reference credits changed).
  (Closes [#6715](https://github.com/fallow-rs/fallow/issues/6715))
