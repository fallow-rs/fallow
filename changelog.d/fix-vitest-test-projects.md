### Fixed

- **Setup files of a Vitest project in a helper call are no longer unused.**
  Fallow reported a `setupFiles` entry as an unused file when the project in
  `test.projects` was a call such as `await defineVitestProject({ ... })` of
  `@nuxt/test-utils/config`. It now reads the config that the call gets.
  A path from the Nuxt `srcDir`, such as `../tests/setup.ts`, works too.
  (Closes [#7208](https://github.com/fallow-rs/fallow/issues/7208))
- **Fallow reads each Vitest project config that a `test.projects` glob
  names.** It skipped a file such as `vitest.config.browser.mts`, and each
  glob with a brace group such as `vitest.config.{e2e,unit}.ts`. The setup
  files and the packages that such a config names were reported as unused.
  (Closes [#7209](https://github.com/fallow-rs/fallow/issues/7209))
