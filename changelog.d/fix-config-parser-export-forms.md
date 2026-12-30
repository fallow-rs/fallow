### Fixed

- **Tool configs are read in more export forms.** Fallow read the config object
  of `module.exports = { ... }` and `export default config`, but it skipped the
  same object in other forms. It then reported the entry files, loaders and
  presets of that config as unused. Fallow now also reads
  `export { config as default }`, `export = config`, `exports = module.exports = config`,
  a call to a function in the same file such as `module.exports = makeConfig()`,
  and a config that `Object.assign` builds. Tools that build each config of a
  list, such as webpack, now also read a list that the config exports by name.
  This applies to each plugin that uses the shared config reader.
