### Fixed

- **`fallow mutation` no longer counts runner setup files as static test files.** When the Bun plugin was active (`@types/bun` or `bun-types` in `package.json`), `[test] preload` and top-level `preload` files in `bunfig.toml` were included in the mutation plan's static test files. Because `bun test` does not list preload files as test files, runs finished with `completion` status `partial` and reason `test-files-not-discovered`. Mutation planning now excludes resolved runner setup files (including `bunfig.toml` preloads and Vitest `setupFiles`) from runner test entry points while keeping them in `support_files` for cache keying.
  (Closes [#6036](https://github.com/fallow-rs/fallow/issues/6036))
