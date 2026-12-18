### Fixed

- **A named re-export behind a shadowed `export *` is now reported as unused.**
  An explicit export of a barrel shadows its `export * from './source'` for that name. The explicit export can be a declaration, a named re-export, an aliased import, or `export * as`.
  The star no longer forwards references to a same-named export of the source. This is also true when both names resolve to the same declaration through another path or through a re-export cycle.
  Bumped `GRAPH_CACHE_VERSION` to `169` (persisted graph reference credits changed).
  (Closes [#6715](https://github.com/fallow-rs/fallow/issues/6715))
