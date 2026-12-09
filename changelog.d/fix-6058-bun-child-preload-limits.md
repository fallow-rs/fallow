### Fixed

- **`fallow mutation` with the `bun-test` runner now runs active mutants in Bun children with `--config=<path>` and in nested `bun test` runs.** Before, a command-line `--config=<path>` option won over `BUN_OPTIONS`, so the child loaded the original code. The wrapper now replaces `--config=<path>` with a copy of that file that puts the Fallow start file first. The config copy now also puts the Fallow start file first in `[test] preload`. A nested `bun test` emits no `exit` event, so the subprocess preload now writes hits in an `afterAll` hook in that case.

  The wrapper also skips option values such as `--preload ./setup.ts`, so it finds a later `--config=<path>` and `--cwd`. Fallow reads `.jsonc` config files as JSON with comments and omits keys with `null` values from JSON configs.

  Bun inside a shell still runs the original code because Bun 1.4.3 does not merge `--config` and reads no global `.bunfig.toml`. Start Bun directly with `Bun.spawn`, `Bun.spawnSync` or `node:child_process` without `shell`, and set the folder with `cwd`.
  (Closes [#6058](https://github.com/fallow-rs/fallow/issues/6058))
