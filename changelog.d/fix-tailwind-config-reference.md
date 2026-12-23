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
- **An `@import` in a Sass file selects the file that the build loads.** Sass
  passes `@import "theme" screen`, `@import url(theme)` and
  `@import "./theme.css"` on to the bundler, which loads `theme.css`. Fallow
  selected `theme.scss`, or accepted a package for a missing `./theme.css`. A
  plain CSS import without an extension also no longer selects a `.scss` file,
  so Fallow now reports such an import as `unresolved-import`.

  Fallow now also reads each path of `@import "a", "b"`, an import without a
  space before the quote, and an import without quotes in a `.sass` file. It
  reported these files as `unused-file`. It no longer reports an
  `unresolved-import` for a `//host/theme.css` URL. (Closes
  [#7323](https://github.com/fallow-rs/fallow/issues/7323))
