### Fixed

- **A dependency that an app declares for a TypeScript workspace package is no
  longer reported as unused when that package leaves out `"private": true`.** A
  package with a `main`, `module` or `exports` entry such as `./src/index.ts` can
  only be used from source, so its packages now count for the app that bundles
  it.
  (Closes [#8046](https://github.com/fallow-rs/fallow/issues/8046))
