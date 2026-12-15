### Fixed

- **Concurrent programmatic audits use separate worker pools.** An audit can no
  longer start on the stack of another audit while a worker waits for the base
  comparison. This prevents a stack overflow in debug builds.
  (Closes [#6519](https://github.com/fallow-rs/fallow/issues/6519))
