### Fixed

- **Fallow follows the Tailwind CSS directives `@config` and `@reference`.**
  Tailwind loads a script through `@config` and a stylesheet through
  `@reference`. Fallow reported these files as `unused-file`, and the packages
  that only these directives name as unused. This applies to stylesheets and to
  the style blocks of `.vue` and `.svelte` files.

  A directive that names a missing file now gives an `unresolved-import`.
  (Closes [#7323](https://github.com/fallow-rs/fallow/issues/7323))
