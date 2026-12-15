### Fixed

- **The TanStack Router plugin reads `srcDirectory` and custom entry paths from `tanstackStart({ ... })`.**
  When a TanStack Start bundler configuration sets `srcDirectory` (for example `"app"`), Fallow resolves `client`, `router`, `server`, `start`, `routesDirectory`, `generatedRouteTree`, and custom `*.entry` overrides under that directory.
  Omitted `srcDirectory` keeps the default `src` directory.
  Fallow rejects paths that traverse outside the project root.
  (Closes [#6656](https://github.com/fallow-rs/fallow/issues/6656))
