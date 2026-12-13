### Fixed

- **`fallow dead-code` no longer reports Lingui config files as unused.** A built-in `lingui` plugin keeps `lingui.config.{js,cjs,ts,mjs}`, `.linguirc`, `.linguirc.json`, `.linguirc.ts` and `.linguirc.js` used. It also reads the config file that a `lingui --config` script names. The plugin credits the packages that the config imports, for example a `@lingui/format-po` formatter. It counts `@lingui/cli` as a tooling dependency. (Closes [#6324](https://github.com/fallow-rs/fallow/issues/6324))
