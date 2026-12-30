### Fixed

- **`fallow fix` no longer removes the plugins of a Vue CLI project.**
  `vue-cli-service` loads every `@vue/cli-plugin-*`, `vue-cli-plugin-*` and
  `@<scope>/vue-cli-plugin-*` package that `package.json` lists, with no config
  and no import, so fallow
  reported them as unused. Without them, commands such as `lint` and
  `test:unit` and the build support for TypeScript are gone. The new `vue-cli`
  plugin treats these packages as used when `@vue/cli-service` is a dependency,
  and it keeps the local plugin files of `vuePlugins.service`. A `package.json`
  with `vuePlugins.resolveFrom` gets neither.
