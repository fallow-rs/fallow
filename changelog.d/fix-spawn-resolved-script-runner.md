### Fixed

- **`unused-file` no longer reports a script that Node starts through the
  resolved CLI of a script runner.** In
  `spawn(process.execPath, [require.resolve("tsx/cli"), "worker.ts"])`, fallow
  now reads the same command as in `spawn("tsx", ["worker.ts"])`. The form also
  works for `ts-node`, `jiti`, `esno` and `vite-node`.
  (Closes [#8096](https://github.com/fallow-rs/fallow/issues/8096))
