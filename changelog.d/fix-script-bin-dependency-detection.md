### Fixed

- **Credit packages referenced through `node_modules/.bin/<name>` paths in `package.json` script arguments.**
  Script analysis previously resolved a `node_modules/.bin/<name>` path only in command position or as a Node.js runner file argument.
  A command that passes a binary path in a flag value (such as `protoc --plugin=./node_modules/.bin/protoc-gen-ts_proto`) now credits the package that provides the binary.
  This covers flag values, positional arguments, environment assignments, Windows paths and `.cmd`/`.exe` shims, workspace-hoisted relative paths, and `sh -c` commands without emitting those arguments as invoked command binaries.
  (Closes [#6622](https://github.com/fallow-rs/fallow/issues/6622))
