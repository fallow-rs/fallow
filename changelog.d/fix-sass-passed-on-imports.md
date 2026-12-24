### Fixed

- **A Sass `@import` with `url()` or a media condition selects the `.css` file
  behind an alias.** Sass leaves such an import in the output, and the bundler
  loads the file. With `theme.css` and `theme.scss` in one directory,
  `@import "@/theme" screen` selected `theme.scss`, and Fallow reported
  `theme.css` as `unused-file`.
  (Refs [#7323](https://github.com/fallow-rs/fallow/issues/7323))
