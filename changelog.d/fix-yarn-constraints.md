### Fixed

- **Fallow recognizes Yarn constraints as project tooling.** The root `yarn.config.cjs` and helpers it imports now count as used in projects declaring Yarn 4 or later in `packageManager`.
  (Closes [#7992](https://github.com/fallow-rs/fallow/issues/7992))
