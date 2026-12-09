### Fixed

- **`fallow mutation` now runs its preload before top-level `bunfig.toml` preloads in Bun child processes.** Before, a Bun child process ran the top-level `preload` of its working folder before preloads in `BUN_OPTIONS`. When that preload imported a source file, the child ran the original code and Fallow reported `no_coverage`. Now the `Bun.spawn` and `Bun.spawnSync` wrapper runs in the test process and in each Bun child. For each child, the wrapper reads the config (`bunfig.toml` or `--config=<path>`) of the working folder. When that config has a top-level `preload`, the wrapper copies it with the Fallow start file first and appends `--config=<path>` to `BUN_OPTIONS`.
  (Closes [#6037](https://github.com/fallow-rs/fallow/issues/6037))
