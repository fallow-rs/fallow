### Fixed

- **webpack and Rspack configs credit `babel-loader` options and `ProvidePlugin` modules.**
  Fallow reported as unused the Babel presets and plugins that the `options` or
  `query` of a `babel-loader` rule name, and the modules that `ProvidePlugin`
  loads for a free variable, such as `{ $: 'jquery' }`. `fallow fix` removed
  them, and the next build failed. A local file that `ProvidePlugin` names
  with `path.resolve(__dirname, ...)` is now used too.
  Next.js configs get the same `babel-loader` credit.
