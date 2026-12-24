### Fixed

- **A package run keeps the inline `framework[]` globs of a repository config.** With `--root packages/app`, Fallow dropped a glob such as `src/routes/**/*.ts`. It then reported the routes as unused, and `fallow fix` could remove an export that the framework uses. The package run now credits the files of the package that the repository run credits. (Closes [#7512](https://github.com/fallow-rs/fallow/issues/7512))
