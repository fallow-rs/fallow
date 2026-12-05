### Fixed

- **`fallow mutation` with the `node-test` runner now runs a child script and a replay through a require hook such as `@babel/register`.** Before, a Node process that a test started, and each replay process, got the subprocess preload through `--import` in `NODE_OPTIONS`. That flag makes Node load the entry file through the ESM loader, and the ESM loader does not call a require hook. A child script with only ESM syntax and an import with no file extension then failed with `ERR_MODULE_NOT_FOUND`. A replay of such a source module failed the same way. Now the preload loads with `--require`, and a replay loads a CommonJS-scope module with `require()`.
  (Closes [#5866](https://github.com/fallow-rs/fallow/issues/5866))
