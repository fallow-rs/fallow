### Fixed

- **`fallow dead-code` reads each local file that a webpack config is built from.** An example is `webpack.common.js`, which `webpack.prod.js` merges. The entries and loaders of that file are in use. Fallow also reads the config that a `webpack --config` script names, `webpack.config.{mts,cts}` and the configs in `.webpack/`.
- **`fallow dead-code` finds a webpack, Rspack or Rsbuild entry that starts at `__dirname`.** `path.resolve(__dirname, "../src/app.js")` in `config/` now names `src/app.js`. Earlier versions ignored the directory of the config.
- **`fallow dead-code` credits the request config of next-intl at a custom path.** It reads the path from the `createNextIntlPlugin` call in `next.config`. The default file can also have a `.tsx` or `.jsx` extension.
