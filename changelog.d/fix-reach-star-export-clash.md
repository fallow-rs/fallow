### Fixed

- **`fallow mutation --reach-selection on` keeps a test file when a new or a removed export can clash through two `export *` statements.** Babel CommonJS (for example `node:test` with `--require @babel/register`) defines each name of an `export *` as a property that is not configurable. When two `export *` statements of one file give the same name from two bindings, the load of that file throws. The reach selection now keeps each test file that runs such a file when an export name of a loaded file is new or removed.
  (Closes [#5530](https://github.com/fallow-rs/fallow/issues/5530))
