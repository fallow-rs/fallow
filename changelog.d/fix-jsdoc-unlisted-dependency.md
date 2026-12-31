### Fixed

- **A package that only a JSDoc type comment names is no longer reported as
  `unlisted-dependency`.** Before, `@type`, `@typedef`, `@param`, `@returns`,
  `@template` and `@import` comments created unlisted-dependency sites. The
  comment does not load the package at run time. This exemption also applies
  when `checkJs` or `@ts-check` is on. Declared packages that a JSDoc comment
  names still receive usage credit. Real TypeScript `import type` statements
  and runtime imports keep their checks. The first run after the upgrade
  rebuilds the extraction and graph caches.
  (Closes [#8100](https://github.com/fallow-rs/fallow/issues/8100))
