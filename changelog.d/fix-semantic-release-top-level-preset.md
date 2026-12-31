### Fixed

- **`fallow dead-code` no longer reports the preset package of a top-level semantic-release `preset` as unused.** A config that sets `preset` at the root, such as `{ "preset": "conventionalcommits" }`, now credits `conventional-changelog-conventionalcommits`, matching plugin-level `preset` handling. Unrelated preset packages are still reported as unused.
  (Closes [#8135](https://github.com/fallow-rs/fallow/issues/8135))
