### Fixed

- **`fallow mutation` with the `node-test` runner now runs a test file with only ESM syntax through a require hook such as `@babel/register`.** Before, the adapter loaded its preload with `--import`. That flag makes Node load each test file through the ESM loader, and the ESM loader does not call a require hook. A test file with only `import` statements and an import with no file extension then failed with `ERR_MODULE_NOT_FOUND`, and the run stopped with `FALLOW_MUTATION_BASELINE_FAILED`. `node --test` ran the same file with no error. The adapter now loads the preload with `--require`, so Node keeps the CommonJS loader for a CommonJS test file.
  (Closes [#5728](https://github.com/fallow-rs/fallow/issues/5728))
