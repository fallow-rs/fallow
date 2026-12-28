### Changed

- **Code configs inherit only the system variables that the worker needs.**
  `ctx.env.get` and `process.env` no longer expose custom variables from the parent process.
  Yarn Plug'n'Play imports that depend on `NODE_OPTIONS` can fail.
  Use relative imports or install dependencies in `node_modules`.
  See [the worker environment](https://github.com/fallow-rs/fallow/blob/main/SECURITY.md#javascript-and-typescript-code-configs) for the list.

### Fixed

- **On Unix, Fallow uses a private temporary directory if the group or other users can write to the worker cache.**
  Fallow keeps the default permissions on the project cache directory.

- **Code configs can read files in folders such as `..cfg`.**
  `ctx.fs` still rejects paths and links that lead outside the project root.
