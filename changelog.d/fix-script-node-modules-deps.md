### Fixed

- **Credit packages referenced through `node_modules/<package>/...` paths in `package.json` script arguments.**
  Script analysis now credits `<package>` and `@scope/<package>` when a script runs or passes a direct file path under `node_modules/` (such as `node node_modules/typescript-native/bin/tsc --noEmit`, workspace-hoisted relative paths, Windows backslash paths, and `--require=./node_modules/<package>/...` flag values).
  Dot-directories such as `.bin`, `.pnpm`, `.vite`, and `.cache` are not credited as package names, and `.bin` paths continue to resolve through binary-name lookup.
  (Closes [#6646](https://github.com/fallow-rs/fallow/issues/6646))
