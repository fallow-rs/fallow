### Fixed

- **`fallow dead-code` no longer reports the parsers and Babel presets that `parserOptions` names.**
  Fallow reads `parserOptions.parser`, as one package or as the map by
  `<script lang>` of `vue-eslint-parser`, the map of
  `parserOptions.templateTokenizer`, and the inline presets and plugins of
  `parserOptions.babelOptions`. It reads them in the ESLint config file and in
  the eslintrc files that its `extends` names: at the top, in `overrides` and
  in `languageOptions`. `fallow fix` therefore keeps these packages.

- **`fallow dead-code` no longer reports `eslint-import-resolver-webpack` when the import settings name `webpack`.**
  Fallow treated `webpack` as a built-in resolver, but it is a separate
  package.
