### Fixed

- **Fallow keeps exports that a bundler alias uses.** An import of `react` can use a replacement package and `@types/react` together. Fallow also recognizes scoped type packages such as `@types/m__ui` for `@m/ui`.
- **`fallow fix` keeps packages that scripts can run through Windows executables.** For example, a script can name `tool.cmd` when the package declares `tool`.
