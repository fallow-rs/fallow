### Fixed

- **Value imports now credit `export declare` functions, variables, classes and enums.**
  The extractor no longer marks ambient value declarations as type-only exports.
  Unused `export declare` value declarations now report as `unused-export` instead of `unused-type`, matching bare value declarations in `.d.ts` files.
  Runtime coverage gaps skip erased `export declare` declarations in `.ts` files, and `fallow fix` refuses to remove the last `export` from a module when doing so leaves a top-level ambient declaration in a script file.
  Fallow rebuilds the parse cache and the graph cache once after the upgrade.
  (Closes [#6553](https://github.com/fallow-rs/fallow/issues/6553))
