### Fixed

- **`fallow mutation` now preserves TanStack Start server-function builder chains imported or re-exported from other project modules.** Cross-file resolution follows project imports, re-export barrels, star re-exports, namespace imports, default exports, and chained builders while keeping schema mutations and unrelated factory calls mutable.
  (Closes [#7854](https://github.com/fallow-rs/fallow/issues/7854))
