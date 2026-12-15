### Fixed

- **Fallow no longer reports ambient TypeScript script files as unused files when a `tsconfig` covers them.**
  This applies to `.ts` and `.tsx` scripts with no top-level `import` or `export`, no runtime statements, and only ambient or global type declarations.
  A leading `/// <reference path>` directive also seeds such a file when the referring config allows global scripts.
  Fallow still reports files with `export {}`, normal exports, runtime code, forced module detection, or neither a covering `tsconfig` nor a reference.
  Fallow rebuilds the parse cache and the graph cache once after the upgrade.
  (Closes [#6634](https://github.com/fallow-rs/fallow/issues/6634))
