### Fixed

- **An alias for a package name in a nested config no longer replaces the real package in a sibling package.** For example, `apps/dash/vite.config.ts` maps `auth-kit` to a local shim and `apps/play/package.json` declares `auth-kit`. Fallow no longer links the imports in `apps/play` to the shim. A shared source file still uses the alias when its nearest `package.json` does not declare the package. (Closes [#7875](https://github.com/fallow-rs/fallow/issues/7875))
