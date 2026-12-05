### Fixed

- **`fallow mutation` on Node 22 now loads CommonJS files in child processes that register async module loader hooks.** Before, when a child command started async loader hooks (for example `node --import tsx child.js`), Node 22 returned no source from the default async load step for CommonJS files, and the synchronous overlay `load` hook failed with `ERR_INVALID_RETURN_PROPERTY_VALUE`. Now the overlay hook reads the CommonJS file from disk when `nextLoad` fails with that nullish-source error, serving either the mutant copy or the original file without crashing.
  (Closes [#5877](https://github.com/fallow-rs/fallow/issues/5877))
