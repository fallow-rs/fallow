### Fixed

- **`fallow dead-code` no longer reports Babel plugins and presets as unused
  when the config keeps them in a constant or gets them from a function.** Fallow
  now reads `presets: makePresets()`, `plugins: [...shared, makePlugin(env)]`
  and a local list that `plugins.push(...)` extends. The function must be a
  top-level function of the config file, and the config must call it. When the
  file changes a list in a way that Fallow cannot follow, the list has no known
  value, as before. The same rule applies to each script config that Fallow
  reads, for example a Vite, Webpack or Jest config.
  (Closes [#7240](https://github.com/fallow-rs/fallow/issues/7240))
