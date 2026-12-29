### Fixed

- **Fallow recognises module tests selected by Jest's `testRegex`.**
  A pattern such as `.*\.test\.m?js$` now selects both `.test.js` and
  `.test.mjs` files, directory prefixes such as `src/` now match nested
  directories, and a literal suffix such as `.*\.spec\.ts$` now selects
  only `.spec.ts` files to match Jest. Fallow also reads arrays of test
  expressions.
  (Closes [#7733](https://github.com/fallow-rs/fallow/issues/7733))
