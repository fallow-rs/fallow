### Fixed

- **`fallow mutation` classifies signal-terminated `bun test` and `node:test` child processes as `runtime_error` instead of `killed`.** When a signal such as `SIGKILL` ends a test process with no failed test, the `bun-test` and `node-test` adapters report `runtime_error`. A test that already failed keeps its kill verdict, and a signal in a later file still marks the kill matrix incomplete. A signal in a control run now faults without memoizing a permanent failure, and the scheduler keeps the signal reason. (Closes [#6126](https://github.com/fallow-rs/fallow/issues/6126))
