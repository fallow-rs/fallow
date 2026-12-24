### Fixed

- **`fallow dead-code` no longer reports a nested Oxlint config as an unused
  file.** Oxlint reads the config file nearest to each file that it lints. When
  a project uses Oxlint, Fallow now keeps `oxlint.config.ts`,
  `oxlint.config.mts` and `.oxlintrc.json` in each directory, and it credits
  the plugins that they name.
  (Closes [#7239](https://github.com/fallow-rs/fallow/issues/7239))
- **`fallow dead-code` no longer reports the config and the theme of a
  VitePress site outside `docs/`.** `vitepress build packages` can name any
  directory as the site.
- **`fallow dead-code` no longer reports the mixin files of `postcss-mixins`.**
  Fallow now reads a static `mixinsDir` or `mixinsFiles` option, in a PostCSS
  config and in a preset module. A file in a sub-folder of `mixinsDir`, and a
  file that a `!` glob of `mixinsFiles` skips, stay reported, because the
  package does not load them. The first run after the update builds the parse
  cache again.
  (Closes [#7241](https://github.com/fallow-rs/fallow/issues/7241))
- **`fallow dead-code` no longer reports the output formatters of
  `markdownlint-cli2`.** Fallow now reads `outputFormatters`,
  `markdownItPlugins` and `customRules` in the JSONC, YAML and JavaScript
  configs. It also credits a local module that these options name. When a
  directory has more than one config, only the config that the tool reads
  credits the packages in these options.
  (Closes [#7242](https://github.com/fallow-rs/fallow/issues/7242))
