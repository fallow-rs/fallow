### Fixed

- **`fallow mutation` now gives the active mutant to a Bun child process of a `bun test` test.** Before, a test that started `bun` with `Bun.spawn` or `node:child_process` and asserted on its output never killed a mutant. The child loaded the original source file, and the dry run did not count the hits of the child for the test. Now the `bun test` adapter sets `BUN_OPTIONS` with a preload, before the project value. Each Bun child serves the instrumented files with the active mutant, and the dry run counts its hits for the test that started it. The test file must reach the source file through a static import, for example `import "./a"`.
  (Closes [#6027](https://github.com/fallow-rs/fallow/issues/6027))
  Thanks [@ismoiliy98](https://github.com/ismoiliy98) for the report in [#6027](https://github.com/fallow-rs/fallow/issues/6027).
