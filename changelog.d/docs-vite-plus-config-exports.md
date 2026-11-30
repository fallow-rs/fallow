### Changed

- **A named export of `vite.config.*` needs an importer in a project that lists only `vite-plus`.** Since 3.51.0, a `vite-plus` dependency enables the Vite plugin. Vite and Vite+ read only the `default` export of the config, so `unused-exports` reports a named export that no module imports. A project that lists `vite` had this result before 3.51.0. Remove the export, or import it from the module that needs it.
  (Closes [#5565](https://github.com/fallow-rs/fallow/issues/5565))
