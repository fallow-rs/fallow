### Fixed

- **Fallow reads the imports of a `.less` file with the rules of Less.** An
  import such as `@import "mixins"` gave a false `unresolved-import`, and
  `mixins.less` a false `unused-file`. Fallow now adds `.less` and `.css` to a
  path without an extension. As a bundler does, it looks next to the stylesheet
  first and in a package next.

  Fallow also reads an import with options, such as
  `@import (reference) "./vars.less"`. You can see new `unresolved-import`
  findings for such an import of a missing file. An import with the `optional`
  option gives no finding for a missing file when Less loads the file. Less
  leaves a `.css` path and an import with the `css` option for the bundler. The
  bundler does not know `optional`, so the build fails and Fallow reports the
  missing file.
- **An import with a variable in its path uses each file that matches.** This
  applies to `@import "@{theme}/vars"` in Less and to
  `@import url("#{$theme}/vars.css")` in Sass. Fallow reported the files as
  `unused-file`. A path without a match gives no finding.
- **A Sass import of a package root resolves.** `@use "pkg"` reads the file that
  the `sass` or `style` field of the package names. Fallow reported the import as
  `unresolved-import` and the package as `unused-dependency`. (Closes
  [#7332](https://github.com/fallow-rs/fallow/issues/7332))
