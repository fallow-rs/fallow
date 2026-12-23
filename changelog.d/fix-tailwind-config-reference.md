### Fixed

- **Fallow follows the Tailwind CSS directives `@config` and `@reference`.**
  Tailwind loads a script through `@config` and a stylesheet through
  `@reference`. Fallow reported these files as `unused-file`, and the packages
  that only these directives name as unused. This applies to stylesheets and to
  the style blocks of `.vue` and `.svelte` files.

  A directive that names a missing file now gives an `unresolved-import`.
  Fallow no longer reads the text of a CSS string as a directive.
  (Closes [#7323](https://github.com/fallow-rs/fallow/issues/7323))
- **A CSS import of a package whose name ends in `.css` resolves.** Fallow
  reported `@import "animate.css"` in a `.css` file as `unresolved-import`, and
  the package as `unused-dependency`. An import that names a key of the
  `imports` map of a package, such as `#theme.css`, also resolves. (Closes
  [#7336](https://github.com/fallow-rs/fallow/issues/7336))
