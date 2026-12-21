### Fixed

- Relative imports and CommonJS `require()` calls resolve filenames that contain
  a literal `?`, such as `./what?.ts` and `./what?.cjs`. Bundler resource
  queries such as `./what.ts?raw` continue to resolve to the target file when
  both files exist.
