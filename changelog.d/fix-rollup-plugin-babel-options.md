### Fixed

- **Rollup configs now credit Babel presets and plugins passed to
  `@rollup/plugin-babel`.** Fallow previously ignored the `presets` and
  `plugins` options inside `babel(...)` and `getBabelOutputPlugin(...)` calls
  in Rollup configs, reporting those packages as unused dev dependencies. The
  Rollup plugin now reads those options with Babel name normalization and
  `[name, options]` tuple support.
  (Closes [#8042](https://github.com/fallow-rs/fallow/issues/8042))
