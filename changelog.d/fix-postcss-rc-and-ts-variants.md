### Fixed

- **`fallow dead-code` now credits PostCSS plugins named in `.postcssrc*` and `postcss.config.{cts,mts}`.** The PostCSS plugin now reads every config location `postcss-load-config` searches, including the JSON and YAML rc forms (`.postcssrc`, `.postcssrc.{json,yaml,yml}`), so plugin packages such as `postcss-preset-env` or `autoprefixer` listed there are no longer reported as unused dependencies. Thanks [@tannn86](https://github.com/tannn86) for the patch.
