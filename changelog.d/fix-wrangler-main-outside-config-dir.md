### Fixed

- **Fallow finds a Wrangler config in a folder that holds no source file.**
  Fallow reported the worker that a `wrangler.jsonc` names as an unused file
  when the `main` of the config was a path such as `../../src/workers/og.ts`.
  It searched for the config only in a folder with source files. The `main` of
  a config in its own workspace package now also counts when it is outside that
  package. This also applies to `--production`.
  (Closes [#7229](https://github.com/fallow-rs/fallow/issues/7229))
