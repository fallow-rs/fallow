### Fixed

- **Mutation reach selection keeps Bun and Node test setup and cleanup probes with their test file.**
  Rechecking a baseline failure preserves the reach records of passing files in other shares.
  ([#5605](https://github.com/fallow-rs/fallow/issues/5605))
