### Fixed

- **`fallow dead-code` no longer reports `@iconify/json` as unused when a
  UnoCSS config uses `presetIcons`.** The preset loads the package by name. The
  credit also applies to `presetIcons` in a Vite, Astro or Nuxt config, and to
  the `unocss.icons` option of a Nuxt config. A config that does
  not use the preset gives no credit. (Closes [#7237](https://github.com/fallow-rs/fallow/issues/7237))
- **`fallow dead-code` no longer reports an `@iconify-json/<set>` package that
  an icon class names.** Fallow now reads `i-<set>-<name>` and
  `i-<set>:<name>` in each source file. Before, it read them only in an `icon`
  property of a Vue file. A template literal with a static set, such as
  `` `i-circle-flags-${code}` ``, and the `name` attribute of `<UIcon>` count
  too. The `icon.clientBundle.icons` and `icon.serverBundle.collections`
  options of a Nuxt config also credit their sets. A set that only a comment
  or a text property such as `label` names stays reported. The first run after
  the update builds the parse cache again.
  (Closes [#7238](https://github.com/fallow-rs/fallow/issues/7238))
