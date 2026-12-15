### Fixed

- **Fallow credits Babel plugins and presets in `@babel/core` calls and in `babel.config.json`, `babel.config.mts` and `.babelrc.cts`.**
  Programmatic calls such as `transformSync`, `transformAsync`, `parseSync` and `loadOptions` now credit packages named in `plugins`, `presets`, `overrides` and `env`.
  Fallow rebuilds the parse cache and the graph cache once after the upgrade.
  (Closes [#6623](https://github.com/fallow-rs/fallow/issues/6623))
