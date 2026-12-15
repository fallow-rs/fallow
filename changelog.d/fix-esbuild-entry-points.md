### Fixed

- Credit files passed in `entryPoints` (string literals, `{ in, out }` objects, and record maps) to programmatic `esbuild` `build`, `buildSync`, and `context` calls so bundled entry files are not reported as unused. (#6642)
